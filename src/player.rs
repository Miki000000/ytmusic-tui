mod download;
mod sidx;
mod staging;
mod stream;

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use color_eyre::Report;
use color_eyre::eyre::{WrapErr as _, eyre};
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Source as _};
use rustypipe::client::RustyPipe;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use self::staging::Staging;
use self::stream::{Reader, Staged, Stream};
use crate::visualizer::Tap;

const TICK: Duration = Duration::from_millis(100);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const VOLUME_MAX: f32 = 100.0;
const VOLUME_CURVE: i32 = 3;
const SEEK_SETTLE: Duration = Duration::from_millis(150);
const END_MARGIN: Duration = Duration::from_secs(1);
const CODEC_HINT: &str = "m4a";

#[derive(Debug)]
pub enum PlayerEvent {
    Position(Duration),
    Length(Duration),
    Paused(bool),
    Restarted,
    Buffering,
    SeekFailed(String),
    Degraded(String),
    Ended,
    Failed(String),
    Unavailable(String),
}

enum Command {
    Reset(u64),
    Loaded(u64, Result<Staged, Report>),
    TogglePause,
    Seek(i32),
    Volume(u8),
}

pub struct Player {
    commands: Sender<Command>,
    ytdlp: PathBuf,
    rp: Option<RustyPipe>,
    http: reqwest::Client,
    ticket: AtomicU64,
    staging: Arc<Staging>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, fm: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fm.debug_struct("Player").finish_non_exhaustive()
    }
}

fn http_client(notes: &Events) -> reqwest::Client {
    let built = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .build();
    match built {
        Ok(client) => client,
        Err(error) => {
            notes.send(PlayerEvent::Degraded(format!(
                "http client without timeouts: {error}"
            )));
            reqwest::Client::default()
        }
    }
}

fn rustypipe_client(notes: &Events) -> Option<RustyPipe> {
    match RustyPipe::builder().no_storage().build() {
        Ok(rp) => Some(rp),
        Err(error) => {
            notes.send(PlayerEvent::Degraded(format!(
                "rustypipe unavailable, using yt-dlp only: {error}"
            )));
            None
        }
    }
}

impl Player {
    /// Must be called inside a tokio runtime, since loads resolve and download on it.
    pub fn spawn(volume: u8, tap: Tap, ytdlp: PathBuf) -> (Self, UnboundedReceiver<PlayerEvent>) {
        let (commands, command_rx) = channel();
        let (events, event_rx) = unbounded_channel();
        let engine_events = Events::new(events.clone());
        let spawned = thread::Builder::new()
            .name("audio".into())
            .spawn(move || run(&command_rx, engine_events, &tap, volume));
        let notes = Events::new(events);
        if let Err(error) = spawned {
            notes.send(PlayerEvent::Unavailable(error.to_string()));
        }
        let http = http_client(&notes);
        let rp = rustypipe_client(&notes);
        let player = Self {
            commands,
            ytdlp,
            rp,
            http,
            ticket: AtomicU64::new(0),
            staging: Arc::new(Staging::new()),
        };
        (player, event_rx)
    }

    fn send(&self, command: Command) {
        // lint-allow(drop-call-result): the audio thread only exits after reporting Unavailable, so a dead receiver was already surfaced
        drop(self.commands.send(command));
    }

    fn reset(&self) {
        let ticket = self.ticket.fetch_add(1, Ordering::SeqCst) + 1;
        self.send(Command::Reset(ticket));
    }

    pub fn load(&self, id: &str) {
        self.reset();
        let ticket = self.ticket.load(Ordering::SeqCst);
        let cached = self.staging.take(id);
        let (ytdlp, rp, http, commands, id) = (
            self.ytdlp.clone(),
            self.rp.clone(),
            self.http.clone(),
            self.commands.clone(),
            id.to_owned(),
        );
        drop(tokio::spawn(async move {
            let loaded = match cached {
                Some(staged) => Ok(staged),
                None => download::fetch(&ytdlp, rp.as_ref(), &http, &id).await,
            };
            if let Ok(staged) = &loaded {
                staged.stream.activate();
            }
            // lint-allow(drop-call-result): the audio thread only exits after reporting Unavailable, so a dead receiver was already surfaced
            drop(commands.send(Command::Loaded(ticket, loaded)));
        }));
    }

    /// Resolves `id` and downloads its first chunk so a later `load` starts at once.
    pub fn prefetch(&self, id: &str) {
        let Some(permits) = self.staging.begin(id) else {
            return;
        };
        let (ytdlp, rp, http, staging, id) = (
            self.ytdlp.clone(),
            self.rp.clone(),
            self.http.clone(),
            Arc::clone(&self.staging),
            id.to_owned(),
        );
        drop(tokio::spawn(async move {
            let staged = async {
                let _permit = permits.acquire().await?;
                download::fetch(&ytdlp, rp.as_ref(), &http, &id).await
            }
            .await
            .ok();
            staging.finish(&id, staged);
        }));
    }

    pub fn stop(&self) {
        self.reset();
    }

    pub fn toggle_pause(&self) {
        self.send(Command::TogglePause);
    }

    pub fn seek(&self, secs: i32) {
        self.send(Command::Seek(secs));
    }

    pub fn set_volume(&self, volume: u8) {
        self.send(Command::Volume(volume));
    }
}

fn gain(volume: u8) -> f32 {
    (f32::from(volume) / VOLUME_MAX).powi(VOLUME_CURVE)
}

fn decode(reader: Reader) -> color_eyre::Result<Decoder<Reader>> {
    Decoder::builder()
        .with_byte_len(reader.len())
        .with_data(reader)
        .with_seekable(false)
        .with_hint(CODEC_HINT)
        .build()
        .wrap_err("cannot decode the audio stream")
}

struct Events {
    tx: UnboundedSender<PlayerEvent>,
    closed: Cell<bool>,
}

impl Events {
    const fn new(tx: UnboundedSender<PlayerEvent>) -> Self {
        Self {
            tx,
            closed: Cell::new(false),
        }
    }

    fn send(&self, event: PlayerEvent) {
        if self.tx.send(event).is_err() {
            self.closed.set(true);
        }
    }
}

struct Current {
    stream: Stream,
    player: rodio::Player,
    duration: Duration,
    announced: bool,
    base: Duration,
}

impl Current {
    fn position(&self) -> Duration {
        self.base + self.player.get_pos()
    }
}

struct Engine<'a> {
    sink: MixerDeviceSink,
    events: Events,
    tap: &'a Tap,
    volume: u8,
    expected: u64,
    current: Option<Current>,
    seek_to: Option<(Duration, Instant)>,
}

fn run(commands: &Receiver<Command>, events: Events, tap: &Tap, volume: u8) {
    let opened = DeviceSinkBuilder::from_default_device()
        .and_then(|builder| builder.with_error_callback(|_| {}).open_stream());
    let mut sink = match opened {
        Ok(sink) => sink,
        Err(error) => {
            events.send(PlayerEvent::Unavailable(error.to_string()));
            return;
        }
    };
    sink.log_on_drop(false);
    let mut engine = Engine {
        sink,
        events,
        tap,
        volume,
        expected: 0,
        current: None,
        seek_to: None,
    };
    while !engine.events.closed.get() {
        match commands.recv_timeout(TICK) {
            Ok(command) => {
                engine.handle(command);
                while let Ok(queued) = commands.try_recv() {
                    engine.handle(queued);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        engine.apply_seek();
        engine.tick();
    }
}

impl Engine<'_> {
    fn drop_current(&mut self) {
        self.current = None;
        self.tap.stop();
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Reset(ticket) => {
                self.expected = ticket;
                self.seek_to = None;
                self.drop_current();
            }
            Command::Loaded(ticket, _) if ticket != self.expected => {}
            Command::Loaded(_, Ok(staged)) => self.start(staged),
            Command::Loaded(_, Err(error)) => {
                self.events.send(PlayerEvent::Failed(error.to_string()));
            }
            Command::TogglePause => self.toggle_pause(),
            Command::Seek(secs) => self.seek(secs),
            Command::Volume(volume) => {
                self.volume = volume;
                if let Some(current) = &self.current {
                    current.player.set_volume(gain(volume));
                }
            }
        }
    }

    fn start(&mut self, staged: Staged) {
        let Staged {
            stream,
            duration,
            head_error,
            ..
        } = staged;
        if let Some(reason) = head_error {
            self.events.send(PlayerEvent::Degraded(format!(
                "rustypipe head failed, using yt-dlp: {reason}"
            )));
        }
        match decode(stream.reader_from_start()) {
            Ok(source) => {
                let player = new_player(&self.sink, self.volume);
                player.append(self.tap.wrap(source));
                if !duration.is_zero() {
                    self.events.send(PlayerEvent::Length(duration));
                }
                self.current = Some(Current {
                    stream,
                    player,
                    duration,
                    announced: false,
                    base: Duration::ZERO,
                });
            }
            Err(error) => self.events.send(PlayerEvent::Failed(error.to_string())),
        }
    }

    fn toggle_pause(&self) {
        let Some(current) = &self.current else {
            return;
        };
        let paused = !current.player.is_paused();
        if paused {
            current.player.pause();
        } else {
            current.player.play();
        }
        self.events.send(PlayerEvent::Paused(paused));
    }

    fn seek(&mut self, secs: i32) {
        let Some(current) = &self.current else {
            return;
        };
        let from = self
            .seek_to
            .map_or_else(|| current.position(), |(pending, _)| pending);
        let delta = Duration::from_secs(u64::from(secs.unsigned_abs()));
        let mut target = if secs >= 0 {
            from.saturating_add(delta)
        } else {
            from.saturating_sub(delta)
        };
        if !current.duration.is_zero() {
            target = target.min(current.duration.saturating_sub(END_MARGIN));
        }
        self.seek_to = Some((target, Instant::now()));
        self.events.send(PlayerEvent::Position(target));
    }

    fn apply_seek(&mut self) {
        let Some((target, _)) = self.seek_to.filter(|(_, at)| at.elapsed() >= SEEK_SETTLE) else {
            return;
        };
        self.seek_to = None;
        if let Err(error) = self.restart_at(target) {
            self.events.send(PlayerEvent::SeekFailed(error.to_string()));
        }
    }

    // The decoder restarts at the fragment holding `target` and discards the lead-in, because a streaming decoder cannot seek and only the fragment needs to be downloaded.
    fn restart_at(&mut self, target: Duration) -> color_eyre::Result<()> {
        let Some(current) = &mut self.current else {
            return Ok(());
        };
        let fragment = current
            .stream
            .fragment_at(target)
            .ok_or_else(|| eyre!("stream has no seek index"))?;
        let reader = current
            .stream
            .reader_from(fragment)
            .ok_or_else(|| eyre!("stream has no seek index"))?;
        if !current.stream.is_buffered(fragment.offset) {
            self.events.send(PlayerEvent::Buffering);
        }
        let was_paused = current.player.is_paused();
        current.player.pause();
        let source = decode(reader)?.skip_duration(target.saturating_sub(fragment.start));
        let player = new_player(&self.sink, self.volume);
        if was_paused {
            player.pause();
        }
        player.append(self.tap.wrap(source));
        current.player = player;
        current.base = target;
        self.events.send(PlayerEvent::Position(target));
        Ok(())
    }

    fn tick(&mut self) {
        let Some(current) = &mut self.current else {
            return;
        };
        if self.seek_to.is_some() {
            return;
        }
        let position = current.position();
        if !current.announced && !current.player.get_pos().is_zero() {
            current.announced = true;
            self.events.send(PlayerEvent::Restarted);
        }
        if current.player.empty() {
            let event = match (current.stream.error(), current.announced) {
                (Some(reason), _) => PlayerEvent::Failed(reason),
                (None, true) => PlayerEvent::Ended,
                (None, false) => PlayerEvent::Failed("decoder produced no audio".into()),
            };
            self.drop_current();
            self.events.send(event);
        } else if current.announced && !current.player.is_paused() {
            self.events.send(PlayerEvent::Position(position));
        }
    }
}

fn new_player(sink: &MixerDeviceSink, volume: u8) -> rodio::Player {
    let player = rodio::Player::connect_new(sink.mixer());
    player.set_volume(gain(volume));
    player
}

#[cfg(test)]
mod tests {
    use super::gain;

    #[test]
    fn volume_curve_is_monotonic_and_unity_at_max() {
        assert!((gain(100) - 1.0).abs() < f32::EPSILON);
        assert!(gain(0).abs() < f32::EPSILON);
        assert!(gain(40) < gain(50));
    }
}
