mod keys;
mod prefetch;

use std::time::{Duration, Instant};

use color_eyre::Result;
use crossterm::event::{Event, EventStream};
use futures_util::StreamExt as _;
use image::DynamicImage;
use ratatui::DefaultTerminal;
use ratatui_image::picker::Picker;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{MissedTickBehavior, interval};

use crate::api::{self, Api};
use crate::auth;
use crate::model::{Collection, LibrarySection, SearchResults, Track};
use crate::player::{Player, PlayerEvent};
use crate::state::{
    Advance, AuthStatus, Data, PlayStatus, Preview, Toast, ToastLevel, View, ViewState,
};
use crate::visualizer::Visualizer;
use crate::{art, ui};
use ratatui::widgets::ListState;

const PREVIEW_CACHE: usize = 32;
const TICK_INTERVAL: Duration = Duration::from_millis(33);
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
    PreviewCover(String, Result<DynamicImage, String>),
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
        mode: RadioMode,
        tracks: Result<Vec<Track>, String>,
    },
}

struct Hovered {
    key: String,
    title: String,
    subtitle: String,
    cover_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RadioMode {
    Replace,
    Append,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Backward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueMode {
    Replace,
    AfterCurrent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResultsFrom {
    Search,
    Library,
}

#[derive(Debug, Clone, Copy)]
enum Source {
    Album,
    Playlist,
    Artist,
}

struct App {
    data: Data,
    view: ViewState,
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
    preview_hover: Option<(String, Instant)>,
    preview_cache: Vec<(String, DynamicImage)>,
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

fn new_app(
    picker: Picker,
) -> Result<(App, UnboundedReceiver<Msg>, UnboundedReceiver<PlayerEvent>)> {
    let (tx, rx) = unbounded_channel();
    let mut data = Data {
        spectrum: vec![0.0; BANDS],
        ..Data::default()
    };
    data.queue.autoplay = true;
    let (player, player_rx) = match Player::spawn(data.playback.volume) {
        Ok((player, events)) => (Some(player), events),
        Err(error) => {
            data.toast = Some(Toast {
                text: format!("mpv unavailable: {error}"),
                level: ToastLevel::Error,
                since: Instant::now(),
            });
            (None, unbounded_channel().1)
        }
    };
    let app = App {
        data,
        view: ViewState::default(),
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
        preview_hover: None,
        preview_cache: Vec::new(),
        origin: View::Search,
        search_seq: 0,
        browse_seq: 0,
        quit: false,
    };
    Ok((app, rx, player_rx))
}

async fn event_loop(terminal: &mut DefaultTerminal, picker: Picker) -> Result<()> {
    let (mut app, mut rx, mut player_rx) = new_app(picker)?;
    if let Some(cookies) = tokio::task::spawn_blocking(auth::load).await? {
        app.start_session(cookies);
    } else {
        app.load_recommended();
    }
    let mut events = EventStream::new();
    let mut tick = interval(TICK_INTERVAL);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    while !app.quit {
        tokio::select! {
            _ = tick.tick() => {
                app.on_tick();
                terminal.draw(|frame| ui::draw(frame, &app.data, &mut app.view)).map(|_| ())?;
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

impl From<Track> for Hovered {
    fn from(track: Track) -> Self {
        Self {
            key: track.id,
            title: track.title,
            subtitle: track.artists,
            cover_url: track.cover_url,
        }
    }
}

impl App {
    fn spawn(&self, fut: impl Future<Output = Msg> + Send + 'static) {
        let tx = self.tx.clone();
        drop(tokio::spawn(async move {
            drop(tx.send(fut.await));
        }));
    }

    fn toast(&mut self, level: ToastLevel, text: impl Into<String>) {
        self.data.toast = Some(Toast {
            text: text.into(),
            level,
            since: Instant::now(),
        });
    }

    fn on_tick(&mut self) {
        self.data.tick = self.data.tick.wrapping_add(1);
        if self
            .data
            .toast
            .as_ref()
            .is_some_and(|t| t.since.elapsed() > TOAST_TTL)
        {
            self.data.toast = None;
        }
        self.prefetch_hovered();
        self.update_preview();
        let playing = self.data.playback.status == PlayStatus::Playing;
        self.viz.fill(&mut self.data.spectrum, playing);
        self.data.spectrum_live = self.viz.is_live();
    }

    fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Search(seq, result) if seq == self.search_seq => self.on_search(result),
            Msg::Browse(seq, result) if seq == self.browse_seq => self.on_browse(result),
            Msg::Lyrics(id, result) if self.data.lyrics.track_id.as_deref() == Some(&id) => {
                self.data.lyrics.loading = false;
                match result {
                    Ok(text) => self.data.lyrics.text = text,
                    Err(error) => self.toast(ToastLevel::Error, format!("Lyrics failed: {error}")),
                }
            }
            Msg::Cover(id, Ok(img))
                if self
                    .data
                    .queue
                    .current_track()
                    .is_some_and(|track| track.id == id) =>
            {
                self.view.cover = Some(self.picker.new_resize_protocol(img));
            }
            Msg::PreviewCover(key, Ok(img)) => self.on_preview_cover(key, img),
            Msg::Login(result) => self.on_login(result),
            Msg::Stream(id, url) => self.streams.finish(id, url),
            Msg::Recommended(result) => self.on_recommended(result),
            Msg::Session(ok) => self.on_session(ok),
            Msg::Library {
                section,
                result,
                expired,
            } if section == self.data.library.section => self.on_library(result, expired),
            Msg::Radio { seed, mode, tracks } => self.on_radio(seed, mode, tracks),
            Msg::Search(..)
            | Msg::Browse(..)
            | Msg::Lyrics(..)
            | Msg::Cover(..)
            | Msg::PreviewCover(_, Err(_))
            | Msg::Library { .. } => {}
        }
    }

    fn on_search(&mut self, result: Result<SearchResults, String>) {
        self.data.search.loading = false;
        match result {
            Ok(results) => {
                self.view
                    .search_list
                    .select((!results.is_empty()).then_some(0));
                self.data.search.results = Some(results);
            }
            Err(error) => self.toast(ToastLevel::Error, format!("Search failed: {error}")),
        }
    }

    fn on_browse(&mut self, result: Result<Collection, String>) {
        self.data.browse.loading = false;
        match result {
            Ok(collection) => {
                let browse = &mut self.data.browse;
                self.view
                    .browse_list
                    .select((!collection.tracks.is_empty()).then_some(0));
                (
                    browse.title,
                    browse.subtitle,
                    browse.cover_url,
                    browse.tracks,
                ) = (
                    collection.title,
                    collection.subtitle,
                    collection.cover_url,
                    collection.tracks,
                );
            }
            Err(error) => self.toast(ToastLevel::Error, format!("Could not open: {error}")),
        }
    }

    fn on_preview_cover(&mut self, key: String, img: DynamicImage) {
        if self.data.preview.as_ref().is_some_and(|p| p.key == key) {
            self.view.preview_cover = Some(self.picker.new_resize_protocol(img.clone()));
        }
        self.preview_cache.retain(|(cached, _)| *cached != key);
        if self.preview_cache.len() >= PREVIEW_CACHE {
            drop(self.preview_cache.remove(0));
        }
        self.preview_cache.push((key, img));
    }

    fn on_recommended(&mut self, result: Result<(String, Vec<Track>), String>) {
        let recommended = &mut self.data.recommended;
        recommended.loading = false;
        match result {
            Ok((label, tracks)) => {
                self.view
                    .recommended_list
                    .select((!tracks.is_empty()).then_some(0));
                (recommended.label, recommended.tracks) = (label, tracks);
            }
            Err(error) => self.toast(
                ToastLevel::Error,
                format!("Recommendations failed: {error}"),
            ),
        }
    }

    fn on_radio(&mut self, seed: Track, mode: RadioMode, tracks: Result<Vec<Track>, String>) {
        let tracks = match tracks {
            Ok(tracks) => tracks,
            Err(error) => {
                self.toast(ToastLevel::Error, format!("Radio failed: {error}"));
                if mode == RadioMode::Append {
                    self.stop();
                }
                return;
            }
        };
        let queue = &mut self.data.queue;
        let start = if mode == RadioMode::Replace {
            queue.tracks = vec![seed];
            0
        } else {
            queue.tracks.len()
        };
        for track in tracks {
            if !queue.tracks.iter().any(|queued| queued.id == track.id) {
                queue.tracks.push(track);
            }
        }
        if mode == RadioMode::Replace {
            queue.current = None;
            queue.reset_history();
        }
        if start < queue.tracks.len() {
            self.play_index(start);
        } else {
            self.stop();
        }
    }

    fn on_player(&mut self, event: PlayerEvent) {
        let pb = &mut self.data.playback;
        match event {
            PlayerEvent::Position(position) if pb.status != PlayStatus::Loading => {
                pb.position = position;
            }
            PlayerEvent::Position(_) => {}
            PlayerEvent::Length(length) => pb.duration = length,
            PlayerEvent::Paused(paused) => {
                self.paused = paused;
                match (pb.status, paused) {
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
            PlayerEvent::Ended => self.advance(Advance::Auto),
            PlayerEvent::Failed(reason) => self.on_failed(&reason),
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
            if let Some(player) = &self.player {
                player.load(&id, None);
                return;
            }
        }
        let title = self
            .data
            .queue
            .current_track()
            .map_or_else(|| "track".to_owned(), |track| track.title.clone());
        self.toast(ToastLevel::Error, format!("Can't play {title}: {reason}"));
        self.failures += 1;
        if self.failures > self.data.queue.tracks.len() {
            self.stop();
        } else {
            self.advance(Advance::Manual);
        }
    }

    fn search(&mut self) {
        let search = &mut self.data.search;
        let query = search.input.trim().to_owned();
        search.editing = false;
        if query.is_empty() {
            search.results = None;
            search.query.clear();
            search.loading = false;
            self.search_seq += 1;
            return;
        }
        search.loading = true;
        search.query.clone_from(&query);
        search.results = None;
        self.search_seq += 1;
        let (seq, kind, api) = (self.search_seq, search.kind, self.api.clone());
        self.spawn(async move {
            Msg::Search(
                seq,
                api.search(kind, &query)
                    .await
                    .map_err(|error| error.to_string()),
            )
        });
    }

    fn open(&mut self, source: Source, id: String, title: String) {
        self.view.browse_list = ListState::default();
        self.data.browse = crate::state::BrowseState {
            title,
            loading: true,
            ..Default::default()
        };
        self.origin = self.data.view;
        self.data.view = View::Browse;
        self.browse_seq += 1;
        let (seq, api) = (self.browse_seq, self.api.clone());
        let authenticated = self.data.auth == AuthStatus::LoggedIn;
        self.spawn(async move {
            let result = match source {
                Source::Album => api.album(&id).await,
                Source::Playlist => api.playlist(&id, authenticated).await,
                Source::Artist => api.artist(&id).await,
            };
            Msg::Browse(seq, result.map_err(|e| e.to_string()))
        });
    }

    fn start_radio(&mut self, seed: Track, mode: RadioMode) {
        if mode == RadioMode::Replace {
            self.toast(
                ToastLevel::Info,
                format!("Starting radio from {}", seed.title),
            );
        } else {
            self.data.playback.status = PlayStatus::Loading;
        }
        let api = self.api.clone();
        self.spawn(async move {
            let tracks = api.radio(&seed.id).await.map_err(|e| e.to_string());
            Msg::Radio { seed, mode, tracks }
        });
    }

    fn play_index(&mut self, i: usize) {
        let Some(track) = self.data.queue.tracks.get(i).cloned() else {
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
        self.data.queue.set_current(i);
        self.view.queue_list.select(Some(i));
        let pb = &mut self.data.playback;
        pb.status = PlayStatus::Loading;
        pb.position = Duration::ZERO;
        pb.duration = track.duration.unwrap_or_default();
        self.view.cover = None;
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
            .data
            .queue
            .peek_next()
            .and_then(|i| self.data.queue.tracks.get(i))
            .map(|t| t.id.clone());
        if let Some(id) = next {
            self.prefetch(&id);
        }
    }

    fn prefetch_hovered(&mut self) {
        let id = self.selected_track().map(|t| t.id);
        match (id, &self.hover) {
            (Some(id), Some((hovered, since))) if *hovered == id => {
                if since.elapsed() >= HOVER_DELAY {
                    self.prefetch(&id);
                }
            }
            (Some(id), _) => self.hover = Some((id, Instant::now())),
            (None, _) => self.hover = None,
        }
    }

    fn update_preview(&mut self) {
        let playing = self.data.queue.current_track().map(|t| t.id.clone());
        let Some(item) = self.hovered().filter(|h| Some(&h.key) != playing.as_ref()) else {
            self.data.preview = None;
            self.view.preview_cover = None;
            self.preview_hover = None;
            return;
        };
        if self
            .data
            .preview
            .as_ref()
            .is_some_and(|p| p.key == item.key)
        {
            return;
        }
        match &self.preview_hover {
            Some((key, since)) if *key == item.key => {
                if since.elapsed() < HOVER_DELAY {
                    return;
                }
            }
            _ => {
                self.preview_hover = Some((item.key, Instant::now()));
                return;
            }
        }
        let cached = self
            .preview_cache
            .iter()
            .find(|(key, _)| *key == item.key)
            .map(|(_, img)| self.picker.new_resize_protocol(img.clone()));
        if cached.is_none()
            && let Some(url) = item.cover_url
        {
            let (http, key) = (self.http.clone(), item.key.clone());
            self.spawn(async move {
                let result = art::fetch(&http, &url).await.map_err(|e| e.to_string());
                Msg::PreviewCover(key, result)
            });
        }
        self.data.preview = Some(Preview {
            key: item.key,
            title: item.title,
            subtitle: item.subtitle,
        });
        self.view.preview_cover = cached;
    }

    fn load_extras(&mut self, track: &Track) {
        if self.data.lyrics.track_id.as_deref() != Some(&track.id) {
            self.view.lyrics_scroll = 0;
            self.data.lyrics = crate::state::LyricsState {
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

    fn advance(&mut self, advance: Advance) {
        if let Some(i) = self.data.queue.next(advance) {
            self.play_index(i);
        } else if let Some(seed) = self
            .data
            .queue
            .autoplay
            .then(|| self.data.queue.current_track().cloned())
            .flatten()
        {
            self.start_radio(seed, RadioMode::Append);
        } else {
            self.stop();
        }
    }

    fn previous(&mut self) {
        if self.data.playback.position > RESTART_THRESHOLD {
            if let Some(i) = self.data.queue.current {
                self.play_index(i);
            }
        } else if let Some(i) = self.data.queue.prev() {
            self.play_index(i);
        }
    }

    fn stop(&mut self) {
        if let Some(player) = &self.player {
            player.stop();
        }
        let pb = &mut self.data.playback;
        pb.status = PlayStatus::Stopped;
        pb.position = Duration::ZERO;
    }

    fn toggle_pause(&mut self) {
        match (self.data.playback.status, &self.player) {
            (PlayStatus::Stopped, _) => {
                let i = self.data.queue.current.unwrap_or(0);
                self.play_index(i);
            }
            (_, Some(player)) => player.toggle_pause(),
            _ => {}
        }
    }

    fn start_session(&mut self, cookies: String) {
        self.data.auth = AuthStatus::Checking;
        let api = self.api.clone();
        self.spawn(async move { Msg::Session(api.authenticate(&cookies).await.is_ok()) });
    }

    fn on_session(&mut self, ok: bool) {
        if !ok {
            self.expire();
            self.load_recommended();
            return;
        }
        self.data.auth = AuthStatus::LoggedIn;
        self.load_recommended();
        if self.data.view == View::Library {
            self.load_library();
        }
    }

    fn expire(&mut self) {
        self.data.auth = AuthStatus::Expired;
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
                self.data.account = None;
                self.data.auth = AuthStatus::LoggedIn;
                self.load_recommended();
                self.toast(ToastLevel::Info, "Signed in");
                self.data.library.items = None;
                if self.data.view == View::Library {
                    self.load_library();
                }
            }
            Err(error) => {
                if let Some(popup) = &mut self.data.account {
                    popup.busy = false;
                }
                self.toast(ToastLevel::Error, format!("Login failed: {error}"));
            }
        }
    }

    fn logout(&mut self) {
        let api = self.api.clone();
        drop(tokio::spawn(async move { api.deauthenticate().await }));
        auth::forget();
        self.data.account = None;
        self.data.auth = AuthStatus::LoggedOut;
        self.load_recommended();
        self.data.library = crate::state::LibraryState::default();
        self.view.library_list = ListState::default();
        self.toast(ToastLevel::Info, "Signed out");
    }

    fn load_recommended(&mut self) {
        self.data.recommended.loading = true;
        let (api, personal) = (self.api.clone(), self.data.auth == AuthStatus::LoggedIn);
        self.spawn(async move {
            let result = api.recommended(personal).await;
            Msg::Recommended(
                result
                    .map(|(label, tracks)| (label.to_owned(), tracks))
                    .map_err(|e| e.to_string()),
            )
        });
    }

    fn load_library(&mut self) {
        let library = &mut self.data.library;
        library.items = None;
        self.view.library_list.select(None);
        if self.data.auth != AuthStatus::LoggedIn {
            library.loading = false;
            return;
        }
        library.loading = true;
        let (api, section) = (self.api.clone(), library.section);
        self.spawn(async move {
            let result = api.library(section).await;
            let expired = result.as_ref().err().is_some_and(api::is_auth_error);
            Msg::Library {
                section,
                result: result.map_err(|error| error.to_string()),
                expired,
            }
        });
    }

    fn on_library(&mut self, result: Result<SearchResults, String>, expired: bool) {
        let library = &mut self.data.library;
        library.loading = false;
        match result {
            Ok(items) => {
                self.view
                    .library_list
                    .select((!items.is_empty()).then_some(0));
                library.items = Some(items);
            }
            Err(_) if expired => self.expire(),
            Err(error) => self.toast(ToastLevel::Error, format!("Library failed: {error}")),
        }
    }
}
