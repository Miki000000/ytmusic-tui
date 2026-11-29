mod keys;
mod prefetch;

use std::time::{Duration, Instant};

use color_eyre::Result;
use crossterm::event::{Event, EventStream};
use futures_util::StreamExt as _;
use image::DynamicImage;
use ratatui::DefaultTerminal;
use ratatui_image::picker::Picker;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::{MissedTickBehavior, interval};

use crate::api::{self, Api};
use crate::auth;
use crate::model::{Collection, SearchResults, Track};
use crate::player::{Player, PlayerEvent};
use crate::state::{AuthStatus, LibrarySection, PlayStatus, State, Toast, ToastLevel, View};
use crate::visualizer::Visualizer;
use crate::{art, ui};

const HOVER_DELAY: Duration = Duration::from_millis(300);
const BANDS: usize = 64;
const TOAST_TTL: Duration = Duration::from_secs(4);
const RESTART_THRESHOLD: Duration = Duration::from_secs(3);

#[derive(Debug)]
enum Msg {
    Search(u64, Result<SearchResults, String>),
    Browse(u64, Result<Collection, String>),
    Lyrics(String, Result<Option<String>, String>),
    Cover(String, Result<DynamicImage, String>),
    Login(Result<(), String>),
    Stream(String, Option<String>),
    Recommended(Result<(String, Vec<Track>), String>),
    Session(bool),
    Library {
        section: LibrarySection,
        result: Result<SearchResults, String>,
        expired: bool,
    },
    Radio {
        seed: Track,
        replace: bool,
        tracks: Result<Vec<Track>, String>,
    },
}

#[derive(Debug, Clone, Copy)]
enum Source {
    Album,
    Playlist,
    Artist,
}

struct App {
    state: State,
    api: Api,
    http: reqwest::Client,
    picker: Picker,
    player: Option<Player>,
    viz: Visualizer,
    tx: UnboundedSender<Msg>,
    paused: bool,
    failures: usize,
    streams: prefetch::Streams,
    direct: Option<String>,
    hover: Option<(String, Instant)>,
    origin: View,
    search_seq: u64,
    browse_seq: u64,
    quit: bool,
}

pub async fn run() -> Result<()> {
    // tmux never answers the capability query, so skip it there: the abandoned reader thread
    // would swallow keystrokes. Elsewhere the query must run before `ratatui::init`.
    let picker = if std::env::var_os("TMUX").is_some() {
        Picker::halfblocks()
    } else {
        tokio::task::spawn_blocking(Picker::from_query_stdio)
            .await?
            .unwrap_or_else(|_| Picker::halfblocks())
    };
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, picker).await;
    ratatui::restore();
    result
}

async fn event_loop(terminal: &mut DefaultTerminal, picker: Picker) -> Result<()> {
    let (tx, mut rx) = unbounded_channel();
    let mut state = State {
        spectrum: vec![0.0; BANDS],
        ..State::default()
    };
    state.queue.autoplay = true;
    let (player, mut player_rx) = match Player::spawn(state.playback.volume) {
        Ok((player, events)) => (Some(player), events),
        Err(e) => {
            state.toast = Some(Toast {
                text: format!("mpv unavailable: {e}"),
                level: ToastLevel::Error,
                since: Instant::now(),
            });
            (None, unbounded_channel().1)
        }
    };
    let mut app = App {
        state,
        api: Api::new()?,
        http: reqwest::Client::new(),
        picker,
        player,
        viz: Visualizer::spawn(),
        tx,
        paused: false,
        failures: 0,
        streams: prefetch::Streams::new(),
        direct: None,
        hover: None,
        origin: View::Search,
        search_seq: 0,
        browse_seq: 0,
        quit: false,
    };
    if let Some(cookies) = auth::load() {
        app.start_session(cookies);
    } else {
        app.load_recommended();
    }
    let mut events = EventStream::new();
    let mut tick = interval(Duration::from_millis(33));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    while !app.quit {
        tokio::select! {
            _ = tick.tick() => {
                app.on_tick();
                terminal.draw(|f| ui::draw(f, &mut app.state)).map(|_| ())?;
            }
            Some(event) = events.next() => {
                if let Event::Key(key) = event? {
                    app.on_key(key);
                }
            }
            Some(msg) = rx.recv() => app.on_msg(msg),
            Some(event) = player_rx.recv() => app.on_player(event),
        }
    }
    Ok(())
}

impl App {
    fn spawn(&self, fut: impl Future<Output = Msg> + Send + 'static) {
        let tx = self.tx.clone();
        drop(tokio::spawn(async move {
            drop(tx.send(fut.await));
        }));
    }

    fn toast(&mut self, level: ToastLevel, text: impl Into<String>) {
        self.state.toast = Some(Toast {
            text: text.into(),
            level,
            since: Instant::now(),
        });
    }

    fn on_tick(&mut self) {
        self.state.tick = self.state.tick.wrapping_add(1);
        if self
            .state
            .toast
            .as_ref()
            .is_some_and(|t| t.since.elapsed() > TOAST_TTL)
        {
            self.state.toast = None;
        }
        self.prefetch_hovered();
        let playing = self.state.playback.status == PlayStatus::Playing;
        self.viz.fill(&mut self.state.spectrum, playing);
        self.state.spectrum_live = self.viz.is_live();
    }

    fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Search(seq, result) if seq == self.search_seq => {
                self.state.search.loading = false;
                match result {
                    Ok(results) => {
                        self.state
                            .search
                            .list
                            .select((!results.is_empty()).then_some(0));
                        self.state.search.results = Some(results);
                    }
                    Err(e) => self.toast(ToastLevel::Error, format!("Search failed: {e}")),
                }
            }
            Msg::Browse(seq, result) if seq == self.browse_seq => {
                self.state.browse.loading = false;
                match result {
                    Ok(c) => {
                        let b = &mut self.state.browse;
                        b.list.select((!c.tracks.is_empty()).then_some(0));
                        (b.title, b.subtitle, b.cover_url, b.tracks) =
                            (c.title, c.subtitle, c.cover_url, c.tracks);
                    }
                    Err(e) => self.toast(ToastLevel::Error, format!("Could not open: {e}")),
                }
            }
            Msg::Lyrics(id, result) if self.state.lyrics.track_id.as_deref() == Some(&id) => {
                self.state.lyrics.loading = false;
                match result {
                    Ok(text) => self.state.lyrics.text = text,
                    Err(e) => self.toast(ToastLevel::Error, format!("Lyrics failed: {e}")),
                }
            }
            Msg::Cover(id, Ok(img))
                if self.state.queue.current_track().is_some_and(|t| t.id == id) =>
            {
                self.state.cover = Some(self.picker.new_resize_protocol(img));
            }
            Msg::Login(result) => self.on_login(result),
            Msg::Stream(id, url) => self.streams.finish(id, url),
            Msg::Recommended(result) => {
                let r = &mut self.state.recommended;
                r.loading = false;
                match result {
                    Ok((label, tracks)) => {
                        r.list.select((!tracks.is_empty()).then_some(0));
                        (r.label, r.tracks) = (label, tracks);
                    }
                    Err(e) => self.toast(ToastLevel::Error, format!("Recommendations failed: {e}")),
                }
            }
            Msg::Session(ok) => self.on_session(ok),
            Msg::Library {
                section,
                result,
                expired,
            } if section == self.state.library.section => self.on_library(result, expired),
            Msg::Radio {
                seed,
                replace,
                tracks,
            } => self.on_radio(seed, replace, tracks),
            Msg::Search(..)
            | Msg::Browse(..)
            | Msg::Lyrics(..)
            | Msg::Cover(..)
            | Msg::Library { .. } => {}
        }
    }

    fn on_radio(&mut self, seed: Track, replace: bool, tracks: Result<Vec<Track>, String>) {
        let tracks = match tracks {
            Ok(t) => t,
            Err(e) => {
                self.toast(ToastLevel::Error, format!("Radio failed: {e}"));
                if !replace {
                    self.stop();
                }
                return;
            }
        };
        let q = &mut self.state.queue;
        let start = if replace {
            q.tracks = vec![seed];
            0
        } else {
            q.tracks.len()
        };
        for t in tracks {
            if !q.tracks.iter().any(|x| x.id == t.id) {
                q.tracks.push(t);
            }
        }
        if replace {
            q.current = None;
            q.reset_history();
        }
        if start < q.tracks.len() {
            self.play_index(start);
        } else {
            self.stop();
        }
    }

    fn on_player(&mut self, event: PlayerEvent) {
        let pb = &mut self.state.playback;
        match event {
            PlayerEvent::Position(p) if pb.status != PlayStatus::Loading => pb.position = p,
            PlayerEvent::Position(_) => {}
            PlayerEvent::Length(d) => pb.duration = d,
            PlayerEvent::Paused(p) => {
                self.paused = p;
                match (pb.status, p) {
                    (PlayStatus::Playing, true) => pb.status = PlayStatus::Paused,
                    (PlayStatus::Paused, false) => pb.status = PlayStatus::Playing,
                    _ => {}
                }
            }
            PlayerEvent::Restarted => {
                self.failures = 0;
                pb.status = if self.paused {
                    PlayStatus::Paused
                } else {
                    PlayStatus::Playing
                };
                self.prefetch_next();
            }
            PlayerEvent::Ended => self.advance(true),
            PlayerEvent::Failed(e) => self.on_failed(&e),
            PlayerEvent::Died => {
                self.player = None;
                self.stop();
                self.toast(ToastLevel::Error, "mpv exited");
            }
        }
    }

    fn on_failed(&mut self, reason: &str) {
        if let Some(id) = self.direct.take() {
            self.streams.forget(&id);
            if let Some(p) = &self.player {
                p.load(&id, None);
                return;
            }
        }
        let title = self
            .state
            .queue
            .current_track()
            .map_or_else(|| "track".to_owned(), |t| t.title.clone());
        self.toast(ToastLevel::Error, format!("Can't play {title}: {reason}"));
        self.failures += 1;
        if self.failures > self.state.queue.tracks.len() {
            self.stop();
        } else {
            self.advance(false);
        }
    }

    fn search(&mut self) {
        let s = &mut self.state.search;
        let query = s.input.trim().to_owned();
        s.editing = false;
        if query.is_empty() {
            s.results = None;
            s.query.clear();
            s.loading = false;
            self.search_seq += 1;
            return;
        }
        s.loading = true;
        s.query.clone_from(&query);
        s.results = None;
        self.search_seq += 1;
        let (seq, kind, api) = (self.search_seq, s.kind, self.api.clone());
        self.spawn(async move {
            Msg::Search(
                seq,
                api.search(kind, &query).await.map_err(|e| e.to_string()),
            )
        });
    }

    fn open(&mut self, source: Source, id: String, title: String) {
        self.state.browse = crate::state::BrowseState {
            title,
            loading: true,
            ..Default::default()
        };
        self.origin = self.state.view;
        self.state.view = View::Browse;
        self.browse_seq += 1;
        let (seq, api) = (self.browse_seq, self.api.clone());
        let authenticated = self.state.auth == AuthStatus::LoggedIn;
        self.spawn(async move {
            let result = match source {
                Source::Album => api.album(&id).await,
                Source::Playlist => api.playlist(&id, authenticated).await,
                Source::Artist => api.artist(&id).await,
            };
            Msg::Browse(seq, result.map_err(|e| e.to_string()))
        });
    }

    fn start_radio(&mut self, seed: Track, replace: bool) {
        if replace {
            self.toast(
                ToastLevel::Info,
                format!("Starting radio from {}", seed.title),
            );
        } else {
            self.state.playback.status = PlayStatus::Loading;
        }
        let api = self.api.clone();
        self.spawn(async move {
            let tracks = api.radio(&seed.id).await.map_err(|e| e.to_string());
            Msg::Radio {
                seed,
                replace,
                tracks,
            }
        });
    }

    fn play_index(&mut self, i: usize) {
        let Some(track) = self.state.queue.tracks.get(i).cloned() else {
            return;
        };
        let Some(player) = &self.player else {
            self.toast(ToastLevel::Error, "mpv is not running");
            return;
        };
        let stream = self.streams.get(&track.id);
        player.load(&track.id, stream.as_deref());
        self.direct = stream.map(|_| track.id.clone());
        self.paused = false;
        self.state.queue.set_current(i);
        self.state.queue.list.select(Some(i));
        let pb = &mut self.state.playback;
        pb.status = PlayStatus::Loading;
        pb.position = Duration::ZERO;
        pb.duration = track.duration.unwrap_or_default();
        self.state.cover = None;
        self.load_extras(&track);
    }

    fn prefetch(&mut self, id: &str) {
        let Some(permits) = self.streams.begin(id) else {
            return;
        };
        let id = id.to_owned();
        self.spawn(async move {
            let url = prefetch::resolve(&id, &permits).await.ok();
            Msg::Stream(id, url)
        });
    }

    fn prefetch_next(&mut self) {
        let next = self
            .state
            .queue
            .peek_next()
            .and_then(|i| self.state.queue.tracks.get(i))
            .map(|t| t.id.clone());
        if let Some(id) = next {
            self.prefetch(&id);
        }
    }

    fn prefetch_hovered(&mut self) {
        let id = self.selected_track().map(|t| t.id);
        match (id, &self.hover) {
            (Some(id), Some((h, since))) if *h == id => {
                if since.elapsed() >= HOVER_DELAY {
                    self.prefetch(&id);
                }
            }
            (Some(id), _) => self.hover = Some((id, Instant::now())),
            (None, _) => self.hover = None,
        }
    }

    fn load_extras(&mut self, track: &Track) {
        if self.state.lyrics.track_id.as_deref() != Some(&track.id) {
            self.state.lyrics = crate::state::LyricsState {
                track_id: Some(track.id.clone()),
                loading: true,
                ..Default::default()
            };
            let (api, id) = (self.api.clone(), track.id.clone());
            self.spawn(async move {
                let result = api.lyrics(&id).await.map_err(|e| e.to_string());
                Msg::Lyrics(id, result)
            });
        }
        if let Some(url) = track.cover_url.clone() {
            let (http, id) = (self.http.clone(), track.id.clone());
            self.spawn(async move {
                let result = art::fetch(&http, &url).await.map_err(|e| e.to_string());
                Msg::Cover(id, result)
            });
        }
    }

    fn advance(&mut self, auto: bool) {
        if let Some(i) = self.state.queue.next(auto) {
            self.play_index(i);
        } else if let Some(seed) = self
            .state
            .queue
            .autoplay
            .then(|| self.state.queue.current_track().cloned())
            .flatten()
        {
            self.start_radio(seed, false);
        } else {
            self.stop();
        }
    }

    fn previous(&mut self) {
        if self.state.playback.position > RESTART_THRESHOLD {
            if let Some(i) = self.state.queue.current {
                self.play_index(i);
            }
        } else if let Some(i) = self.state.queue.prev() {
            self.play_index(i);
        }
    }

    fn stop(&mut self) {
        if let Some(p) = &self.player {
            p.stop();
        }
        let pb = &mut self.state.playback;
        pb.status = PlayStatus::Stopped;
        pb.position = Duration::ZERO;
    }

    fn toggle_pause(&mut self) {
        match (self.state.playback.status, &self.player) {
            (PlayStatus::Stopped, _) => {
                let i = self.state.queue.current.unwrap_or(0);
                self.play_index(i);
            }
            (_, Some(p)) => p.toggle_pause(),
            _ => {}
        }
    }

    fn start_session(&mut self, cookies: String) {
        self.state.auth = AuthStatus::Checking;
        let api = self.api.clone();
        self.spawn(async move { Msg::Session(api.authenticate(&cookies).await.is_ok()) });
    }

    fn on_session(&mut self, ok: bool) {
        if !ok {
            self.expire();
            self.load_recommended();
            return;
        }
        self.state.auth = AuthStatus::LoggedIn;
        self.load_recommended();
        if self.state.view == View::Library {
            self.load_library();
        }
    }

    fn expire(&mut self) {
        self.state.auth = AuthStatus::Expired;
        self.toast(
            ToastLevel::Error,
            "Session expired, press L to sign in again",
        );
    }

    fn login(&self, browser: String) {
        let api = self.api.clone();
        self.spawn(async move {
            let result = async {
                let netscape = auth::extract(&browser).await?;
                auth::login(&api, &netscape).await
            }
            .await;
            Msg::Login(result.map_err(|e| e.to_string()))
        });
    }

    fn on_login(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.state.account = None;
                self.state.auth = AuthStatus::LoggedIn;
                self.load_recommended();
                self.toast(ToastLevel::Info, "Signed in");
                self.state.library.items = None;
                if self.state.view == View::Library {
                    self.load_library();
                }
            }
            Err(e) => {
                if let Some(popup) = &mut self.state.account {
                    popup.busy = false;
                }
                self.toast(ToastLevel::Error, format!("Login failed: {e}"));
            }
        }
    }

    fn logout(&mut self) {
        let api = self.api.clone();
        drop(tokio::spawn(async move { api.deauthenticate().await }));
        auth::forget();
        self.state.account = None;
        self.state.auth = AuthStatus::LoggedOut;
        self.load_recommended();
        self.state.library = crate::state::LibraryState::default();
        self.toast(ToastLevel::Info, "Signed out");
    }

    fn load_recommended(&mut self) {
        self.state.recommended.loading = true;
        let (api, personal) = (self.api.clone(), self.state.auth == AuthStatus::LoggedIn);
        self.spawn(async move {
            let result = api.recommended(personal).await;
            Msg::Recommended(
                result
                    .map(|(l, t)| (l.to_owned(), t))
                    .map_err(|e| e.to_string()),
            )
        });
    }

    fn load_library(&mut self) {
        let lib = &mut self.state.library;
        lib.items = None;
        lib.list.select(None);
        if self.state.auth != AuthStatus::LoggedIn {
            lib.loading = false;
            return;
        }
        lib.loading = true;
        let (api, section) = (self.api.clone(), lib.section);
        self.spawn(async move {
            let result = api.library(section).await;
            let expired = result.as_ref().err().is_some_and(api::is_auth_error);
            Msg::Library {
                section,
                result: result.map_err(|e| e.to_string()),
                expired,
            }
        });
    }

    fn on_library(&mut self, result: Result<SearchResults, String>, expired: bool) {
        let lib = &mut self.state.library;
        lib.loading = false;
        match result {
            Ok(items) => {
                lib.list.select((!items.is_empty()).then_some(0));
                lib.items = Some(items);
            }
            Err(_) if expired => self.expire(),
            Err(e) => self.toast(ToastLevel::Error, format!("Library failed: {e}")),
        }
    }
}
