use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use color_eyre::Result;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const CONNECT_ATTEMPTS: u32 = 50;
const CONNECT_RETRY: Duration = Duration::from_millis(100);
const OBSERVED: [(u8, &str); 3] = [(1, "time-pos"), (2, "duration"), (3, "pause")];

#[derive(Debug)]
pub enum PlayerEvent {
    Position(Duration),
    Length(Duration),
    Paused(bool),
    Restarted,
    Ended,
    Failed(String),
    Died,
}

#[derive(Debug)]
pub struct Player {
    _child: Child,
    commands: UnboundedSender<String>,
    socket: PathBuf,
}

impl Player {
    pub fn spawn(volume: u8) -> Result<(Self, UnboundedReceiver<PlayerEvent>)> {
        let socket = dirs::runtime_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("ytmusic-tui-{}.sock", std::process::id()));
        let child = Command::new("mpv")
            .args([
                "--idle=yes",
                "--no-video",
                "--no-terminal",
                "--ytdl-format=bestaudio",
            ])
            .arg(format!("--volume={volume}"))
            .arg(format!("--input-ipc-server={}", socket.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let (commands, command_rx) = unbounded_channel();
        let (events, event_rx) = unbounded_channel();
        drop(tokio::spawn(run(socket.clone(), command_rx, events)));
        Ok((
            Self {
                _child: child,
                commands,
                socket,
            },
            event_rx,
        ))
    }

    fn send(&self, args: &Value) {
        drop(self.commands.send(json!({ "command": args }).to_string()));
    }

    pub fn load(&self, id: &str, stream: Option<&str>) {
        self.send(&json!(["set_property", "pause", false]));
        let url = stream.map_or_else(
            || format!("https://music.youtube.com/watch?v={id}"),
            str::to_owned,
        );
        self.send(&json!(["loadfile", url, "replace"]));
    }

    pub fn stop(&self) {
        self.send(&json!(["stop"]));
    }

    pub fn toggle_pause(&self) {
        self.send(&json!(["cycle", "pause"]));
    }

    pub fn seek(&self, secs: i32) {
        self.send(&json!(["seek", secs, "relative"]));
    }

    pub fn set_volume(&self, volume: u8) {
        self.send(&json!(["set_property", "volume", volume]));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        drop(std::fs::remove_file(&self.socket));
    }
}

async fn connect(socket: &PathBuf) -> Option<UnixStream> {
    for _ in 0..CONNECT_ATTEMPTS {
        if let Ok(stream) = UnixStream::connect(socket).await {
            return Some(stream);
        }
        tokio::time::sleep(CONNECT_RETRY).await;
    }
    None
}

async fn run(
    socket: PathBuf,
    mut commands: UnboundedReceiver<String>,
    events: UnboundedSender<PlayerEvent>,
) {
    let Some(stream) = connect(&socket).await else {
        drop(events.send(PlayerEvent::Failed("could not connect to mpv".into())));
        return;
    };
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    for (id, name) in OBSERVED {
        let line = json!({ "command": ["observe_property", id, name] }).to_string();
        if write
            .write_all(format!("{line}\n").as_bytes())
            .await
            .is_err()
        {
            return;
        }
    }
    loop {
        tokio::select! {
            Some(line) = commands.recv() => {
                if write.write_all(format!("{line}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    if let Some(event) = parse(&line) {
                        drop(events.send(event));
                    }
                }
                _ => break,
            },
        }
    }
    drop(events.send(PlayerEvent::Died));
}

fn secs(value: &Value) -> Option<Duration> {
    Duration::try_from_secs_f64(value.as_f64()?).ok()
}

fn parse(line: &str) -> Option<PlayerEvent> {
    let message: Value = serde_json::from_str(line).ok()?;
    match message.get("event")?.as_str()? {
        "property-change" => {
            let data = message.get("data")?;
            match message.get("name")?.as_str()? {
                "time-pos" => secs(data).map(PlayerEvent::Position),
                "duration" => secs(data).map(PlayerEvent::Length),
                "pause" => data.as_bool().map(PlayerEvent::Paused),
                _ => None,
            }
        }
        "playback-restart" => Some(PlayerEvent::Restarted),
        "end-file" => match message.get("reason")?.as_str()? {
            "eof" => Some(PlayerEvent::Ended),
            "error" => Some(PlayerEvent::Failed(
                message
                    .get("file_error")
                    .and_then(Value::as_str)
                    .unwrap_or("playback failed")
                    .to_owned(),
            )),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{PlayerEvent, parse};

    #[test]
    fn parses_events() {
        assert!(matches!(
            parse(r#"{"event":"property-change","name":"pause","data":true}"#),
            Some(PlayerEvent::Paused(true))
        ));
        assert!(matches!(
            parse(r#"{"event":"end-file","reason":"eof"}"#),
            Some(PlayerEvent::Ended)
        ));
        assert!(parse(r#"{"event":"end-file","reason":"stop"}"#).is_none());
    }
}
