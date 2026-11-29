mod covers;
mod keys;
mod report;

mod prefetch;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use color_eyre::Result;
use crossterm::event::{Event, EventStream};
use crossterm::style::Print;
use crossterm::terminal::SetTitle;
use futures_util::StreamExt as _;
use image::DynamicImage;
use ratatui::DefaultTerminal;
use ratatui_image::picker::Picker;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{MissedTickBehavior, interval};

use crate::api::{self, Api, Page, Pager};
use crate::applog::log;
use crate::auth;
use crate::model::{
    Album, Artist, Collection, CookieSource, HomeSection, LibrarySection, Playlist, SearchResults,
    Track,
};
use crate::player::{Player, PlayerEvent};
use crate::state::{
    Advance, AuthStatus, Data, Mix, More, PlayStatus, PlaylistsFocus, Preview, Toast, ToastLevel,
    View, ViewState,
};
use crate::visualizer::Visualizer;
use crate::{art, ui};
use ratatui::widgets::ListState;

const APP_TITLE: &str = "ytmusic-tui";
// xterm window-title stack, so the shell's own title returns on exit.
const PUSH_TITLE: &str = "\x1b[22;0t";
const POP_TITLE: &str = "\x1b[23;0t";
const TICK_INTERVAL: Duration = Duration::from_millis(33);
const LOAD_MORE_MARGIN: usize = 5;
const BANDS: usize = 64;
const TOAST_TTL: Duration = Duration::from_secs(4);
const RESTART_THRESHOLD: Duration = Duration::from_secs(3);

#[derive(Debug)]
enum Msg {
    Search(u64, Result<Page>),
    Browse(u64, Result<Collection>),
    Lyrics(String, Result<Option<String>>),
    Cover(String, Result<DynamicImage>),
    PreviewCover(String, Result<DynamicImage>),
    Login(Result<()>),
    SignedOut(Result<()>),
    Refreshed(Result<()>),
    Playlist(u64, Result<Page>),
    Home(HomeLoad),
    Session(bool),
    Library {
        section: LibrarySection,
        seq: u64,
        result: Result<Page>,
        expired: bool,
    },
    More(MoreFor, Result<Option<Page>>),
    Radio {
        seed: Track,
        mode: RadioMode,
        tracks: Result<Vec<Track>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refresh {
    Ready,
    Running,
    Spent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoreFor {
    Playlist(u64),
    Search(u64),
    Library(LibrarySection, u64),
}

#[derive(Debug)]
struct HomeLoad {
    listen_again: Result<Vec<Track>>,
    for_you: Result<(String, Vec<Track>)>,
    playlists: Result<Vec<Playlist>>,
}

struct Hovered {
    key: String,
    title: String,
    subtitle: String,
    cover_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RadioMode {
    Mix,
    Autoplay,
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
    covers: covers::Covers,
    origin: View,
    search_seq: u64,
    library_seq: u64,
    search_pager: Option<Pager>,
    library_pager: Option<Pager>,
    browse_seq: u64,
    quit: bool,
    refresh: Refresh,
    playlist_seq: u64,
    playlist_pager: Option<Pager>,
}

pub async fn run(ytdlp: PathBuf) -> Result<()> {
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
    let pushed = push_title();
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        if pop_title().is_err() {
            // The terminal is already unusable here, so the original title cannot be restored.
        }
        previous_hook(panic_info);
    }));
    let result = event_loop(&mut terminal, picker, ytdlp).await;
    let popped = pop_title();
    ratatui::restore();
    pushed?;
    result.and_then(|()| popped.map_err(Into::into))
}

fn push_title() -> std::io::Result<()> {
    crossterm::execute!(std::io::stdout(), Print(PUSH_TITLE), SetTitle(APP_TITLE))
}

fn pop_title() -> std::io::Result<()> {
    crossterm::execute!(std::io::stdout(), Print(POP_TITLE))
}

fn window_title(data: &Data) -> String {
    match data.queue.current_track() {
        Some(track) if data.playback.status != PlayStatus::Stopped => {
            format!("♫ {} · {} — {APP_TITLE}", track.title, track.artists)
        }
        _ => APP_TITLE.to_owned(),
    }
}

fn sync_title(data: &Data, shown: &mut String) -> std::io::Result<()> {
    let title = window_title(data);
    if title == *shown {
        return Ok(());
    }
    crossterm::execute!(std::io::stdout(), SetTitle(&title))?;
    *shown = title;
    Ok(())
}

fn new_app(
    picker: Picker,
    ytdlp: PathBuf,
) -> Result<(App, UnboundedReceiver<Msg>, UnboundedReceiver<PlayerEvent>)> {
    let (tx, rx) = unbounded_channel();
    let mut data = Data {
        spectrum: vec![0.0; BANDS],
        ..Data::default()
    };
    data.queue.autoplay = true;
    let api = Api::new()?;
    let viz = Visualizer::new();
    let (player, player_rx) = Player::spawn(data.playback.volume, viz.tap(), ytdlp);
    let app = App {
        data,
        view: ViewState::default(),
        api,
        http: reqwest::Client::new(),
        picker,
        player: Some(player),
        viz,
        tx,
        paused: false,
        failures: 0,
        covers: covers::Covers::default(),
        origin: View::Search,
        search_seq: 0,
        library_seq: 0,
        search_pager: None,
        library_pager: None,
        browse_seq: 0,
        quit: false,
        refresh: Refresh::Ready,
        playlist_seq: 0,
        playlist_pager: None,
    };
    Ok((app, rx, player_rx))
}

async fn event_loop(terminal: &mut DefaultTerminal, picker: Picker, ytdlp: PathBuf) -> Result<()> {
    let (mut app, mut rx, mut player_rx) = new_app(picker, ytdlp)?;
    let stored = tokio::task::spawn_blocking(|| match auth::load() {
        Ok(cookies) => cookies,
        Err(error) => {
            log("read saved cookies", &format!("{error:#}"));
            None
        }
    })
    .await?;
    if let Some(cookies) = stored {
        app.start_session(cookies);
    } else {
        app.load_home();
    }
    let mut shown_title = String::from(APP_TITLE);
    let mut events = EventStream::new();
    let mut tick = interval(TICK_INTERVAL);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    while !app.quit {
        tokio::select! {
            _ = tick.tick() => {
                app.on_tick();
                sync_title(&app.data, &mut shown_title)?;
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

impl From<&Track> for Hovered {
    fn from(track: &Track) -> Self {
        Self {
            key: track.id.clone(),
            title: track.title.clone(),
            subtitle: track.artists.clone(),
            cover_url: track.cover_url.clone(),
        }
    }
}

impl From<&Album> for Hovered {
    fn from(album: &Album) -> Self {
        Self {
            key: album.id.clone(),
            title: album.title.clone(),
            subtitle: album.artists.clone(),
            cover_url: album.cover_url.clone(),
        }
    }
}

impl From<&Artist> for Hovered {
    fn from(artist: &Artist) -> Self {
        Self {
            key: artist.id.clone(),
            title: artist.name.clone(),
            subtitle: artist
                .subscribers
                .map_or_else(String::new, |count| format!("{count} subscribers")),
            cover_url: artist.cover_url.clone(),
        }
    }
}

impl From<&Playlist> for Hovered {
    fn from(playlist: &Playlist) -> Self {
        Self {
            key: playlist.id.clone(),
            title: playlist.title.clone(),
            subtitle: playlist.owner.clone().unwrap_or_default(),
            cover_url: playlist.cover_url.clone(),
        }
    }
}

impl App {
    fn spawn(&self, fut: impl Future<Output = Msg> + Send + 'static) {
        let tx = self.tx.clone();
        drop(tokio::spawn(async move {
            if tx.send(fut.await).is_err() {
                // The receiver is gone only while the app quits, so a late result is rightly discarded.
            }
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
        self.update_covers();
        self.load_more();
        let playing = self.data.playback.status == PlayStatus::Playing;
        if playing {
            self.prefetch_next();
        }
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
                    Err(error) => self.fail("load lyrics", &error),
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
            Msg::PreviewCover(key, result) => self.on_preview_cover(key, result),
            Msg::Login(result) => self.on_login(result),
            Msg::SignedOut(Err(error)) => self.fail("finish signing out", &error),
            Msg::Refreshed(result) => self.on_refreshed(result),
            Msg::Playlist(seq, result) => self.on_playlist(seq, result),
            Msg::Home(load) => self.on_home(load),
            Msg::Session(ok) => self.on_session(ok),
            Msg::Library {
                section,
                seq,
                result,
                expired,
            } if section == self.data.library.section && seq == self.library_seq => {
                self.on_library(result, expired);
            }
            Msg::More(target, result) => self.on_more(target, result),
            Msg::Radio { seed, mode, tracks } => self.on_radio(&seed.id, mode, tracks),
            Msg::Search(..)
            | Msg::Browse(..)
            | Msg::Lyrics(..)
            | Msg::Cover(..)
            | Msg::SignedOut(Ok(()))
            | Msg::Library { .. } => {}
        }
    }

    const fn more_state(has_pager: bool) -> More {
        if has_pager {
            More::Available
        } else {
            More::Exhausted
        }
    }

    fn on_search(&mut self, result: Result<Page>) {
        self.data.search.loading = false;
        match result {
            Ok(page) => {
                self.view
                    .search_list
                    .select((!page.results.is_empty()).then_some(0));
                self.data.search.more = Self::more_state(page.pager.is_some());
                self.search_pager = page.pager;
                self.data.search.results = Some(page.results);
            }
            Err(error) => self.fail("search", &error),
        }
    }

    fn on_playlist(&mut self, seq: u64, result: Result<Page>) {
        if seq != self.playlist_seq {
            return;
        }
        match (result, self.data.home.open.as_mut()) {
            (Ok(page), Some(open)) => {
                if let SearchResults::Songs(tracks) = page.results {
                    open.tracks = tracks;
                }
                open.loading = false;
                open.more = Self::more_state(page.pager.is_some());
                self.playlist_pager = page.pager;
                self.view
                    .home_tracks_list
                    .select((!open.tracks.is_empty()).then_some(0));
            }
            (Err(error), _) => {
                self.close_playlist();
                self.fail("open that playlist", &error);
            }
            (Ok(_), None) => {}
        }
    }

    fn on_more_playlist(&mut self, seq: u64, result: Result<Option<Page>>) {
        let Some(open) = self
            .data
            .home
            .open
            .as_mut()
            .filter(|_| seq == self.playlist_seq)
        else {
            return;
        };
        match result {
            Ok(Some(page)) => {
                if let SearchResults::Songs(tracks) = page.results {
                    open.tracks.extend(tracks);
                }
                open.more = Self::more_state(page.pager.is_some());
                self.playlist_pager = page.pager;
            }
            Ok(None) => open.more = More::Exhausted,
            Err(error) => {
                open.more = More::Exhausted;
                self.fail("load more", &error);
            }
        }
    }

    fn on_more(&mut self, target: MoreFor, result: Result<Option<Page>>) {
        if let MoreFor::Playlist(seq) = target {
            self.on_more_playlist(seq, result);
            return;
        }
        let (current, results, pager_slot, more) = match target {
            MoreFor::Playlist(_) => return,
            MoreFor::Search(seq) => (
                seq == self.search_seq,
                &mut self.data.search.results,
                &mut self.search_pager,
                &mut self.data.search.more,
            ),
            MoreFor::Library(section, seq) => (
                section == self.data.library.section && seq == self.library_seq,
                &mut self.data.library.items,
                &mut self.library_pager,
                &mut self.data.library.more,
            ),
        };
        if !current {
            return;
        }
        match result {
            Ok(Some(page)) => {
                if let Some(items) = results {
                    items.extend(page.results);
                }
                *more = Self::more_state(page.pager.is_some());
                *pager_slot = page.pager;
            }
            Ok(None) => *more = More::Exhausted,
            Err(error) => {
                *more = More::Exhausted;
                self.fail("load more", &error);
            }
        }
    }

    fn load_more(&mut self) {
        let (target, pager, selected, len, more) = match self.data.view {
            View::Search => (
                MoreFor::Search(self.search_seq),
                &mut self.search_pager,
                self.view.search_list.selected(),
                self.data
                    .search
                    .results
                    .as_ref()
                    .map_or(0, SearchResults::len),
                &mut self.data.search.more,
            ),
            View::Library => (
                MoreFor::Library(self.data.library.section, self.library_seq),
                &mut self.library_pager,
                self.view.library_list.selected(),
                self.data
                    .library
                    .items
                    .as_ref()
                    .map_or(0, SearchResults::len),
                &mut self.data.library.more,
            ),
            View::Home
                if self.data.home.section == HomeSection::Playlists
                    && self.data.home.focus == PlaylistsFocus::Tracks =>
            {
                let Some(open) = self.data.home.open.as_mut() else {
                    return;
                };
                (
                    MoreFor::Playlist(self.playlist_seq),
                    &mut self.playlist_pager,
                    self.view.home_tracks_list.selected(),
                    open.tracks.len(),
                    &mut open.more,
                )
            }
            View::Home | View::Browse | View::Queue | View::Lyrics => return,
        };
        let near_end = selected.is_some_and(|row| row + LOAD_MORE_MARGIN >= len);
        if *more != More::Available || !near_end {
            return;
        }
        let Some(pager) = pager.take() else {
            return;
        };
        *more = More::Loading;
        let api = self.api.clone();
        self.spawn(async move { Msg::More(target, api.more(pager).await) });
    }

    fn on_browse(&mut self, result: Result<Collection>) {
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
            Err(error) => self.fail("open that", &error),
        }
    }

    fn on_preview_cover(&mut self, key: String, result: Result<DynamicImage>) {
        self.covers.finish(key, result.ok(), Instant::now());
    }

    fn on_home(&mut self, load: HomeLoad) {
        self.data.home.loading = false;
        match load.listen_again {
            Ok(tracks) => self.data.home.listen_again = tracks,
            Err(error) if api::is_auth_error(&error) => self.expire(),
            Err(error) => self.fail("load Listen again", &error),
        }
        match load.for_you {
            Ok((label, tracks)) => {
                (self.data.home.for_you_label, self.data.home.for_you) = (label, tracks);
            }
            Err(error) => self.fail("load recommendations", &error),
        }
        match load.playlists {
            Ok(playlists) => self.data.home.playlists = playlists,
            Err(error) if api::is_auth_error(&error) => self.expire(),
            Err(error) => self.fail("load your playlists", &error),
        }
        let first = (!self.data.home.tracks().is_empty()).then_some(0);
        self.view.home_list.select(first);
        if self.view.home_playlists_list.selected().is_none() {
            self.view
                .home_playlists_list
                .select((!self.data.home.playlists.is_empty()).then_some(0));
        }
    }

    fn on_radio(&mut self, seed_id: &str, mode: RadioMode, tracks: Result<Vec<Track>>) {
        let still_wanted = match mode {
            RadioMode::Mix => self
                .data
                .queue
                .mix
                .as_ref()
                .is_some_and(|mix| mix.seed_id == seed_id),
            RadioMode::Autoplay => true,
        };
        if !still_wanted {
            return;
        }
        let tracks = match tracks {
            Ok(tracks) => tracks,
            Err(error) => {
                self.fail("start the mix", &error);
                if mode == RadioMode::Autoplay {
                    self.stop();
                }
                return;
            }
        };
        let queue = &mut self.data.queue;
        let start = queue.tracks.len();
        for track in tracks {
            if !queue.tracks.iter().any(|queued| queued.id == track.id) {
                queue.tracks.push(track);
            }
        }
        if mode == RadioMode::Autoplay {
            if start < queue.tracks.len() {
                self.play_index(start);
            } else {
                self.stop();
            }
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
            }
            PlayerEvent::Ended => self.advance(Advance::Auto),
            PlayerEvent::Failed(reason) => self.on_failed(&reason),
            PlayerEvent::Buffering => self.toast(ToastLevel::Info, "Buffering to seek…"),
            PlayerEvent::Degraded(detail) => log("player", &detail),
            PlayerEvent::SeekFailed(reason) => {
                self.fail_with("Couldn't seek", &reason);
            }
            PlayerEvent::Unavailable(reason) => {
                self.player = None;
                self.stop();
                self.fail_with("Audio isn't available", &reason);
            }
        }
    }

    fn on_failed(&mut self, reason: &str) {
        let title = self
            .data
            .queue
            .current_track()
            .map_or_else(|| "track".to_owned(), |track| track.title.clone());
        self.fail_with(&format!("Can't play {title}"), reason);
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
            self.data.view = View::Home;
            return;
        }
        search.loading = true;
        search.more = More::Exhausted;
        self.search_pager = None;
        search.query.clone_from(&query);
        search.results = None;
        self.search_seq += 1;
        let (seq, kind, api) = (self.search_seq, search.kind, self.api.clone());
        self.spawn(async move { Msg::Search(seq, api.search(kind, &query).await) });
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
            Msg::Browse(seq, result)
        });
    }

    pub fn start_mix(&mut self, seed: Track) {
        let queue = &mut self.data.queue;
        queue.mix = Some(Mix {
            seed_id: seed.id.clone(),
            title: seed.title.clone(),
        });
        queue.tracks = vec![seed.clone()];
        queue.current = None;
        queue.reset_history();
        self.play_index(0);
        self.fetch_radio(seed, RadioMode::Mix);
    }

    fn fetch_radio(&mut self, seed: Track, mode: RadioMode) {
        if mode == RadioMode::Autoplay {
            self.data.playback.status = PlayStatus::Loading;
        }
        let api = self.api.clone();
        self.spawn(async move {
            let tracks = api.radio(&seed.id).await;
            Msg::Radio { seed, mode, tracks }
        });
    }

    fn play_index(&mut self, i: usize) {
        let Some(track) = self.data.queue.tracks.get(i).cloned() else {
            return;
        };
        let Some(player) = &self.player else {
            self.toast(ToastLevel::Error, "Audio output isn't available");
            return;
        };
        player.load(&track.id);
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

    fn update_covers(&mut self) {
        let now = Instant::now();
        let (rows, selected) = self.window();
        let mut order: Vec<usize> = (0..rows.len()).collect();
        order.sort_by_key(|row| row.abs_diff(selected.unwrap_or(0)));
        for row in order.iter().filter_map(|row| rows.get(*row)) {
            if !self.covers.touch(&row.key, now)
                && self.covers.can_start()
                && let Some(url) = row.cover_url.clone()
            {
                self.covers.begin(&row.key);
                let (http, key) = (self.http.clone(), row.key.clone());
                self.spawn(async move {
                    let result = art::fetch(&http, &url, art::THUMB_SIDE).await;
                    Msg::PreviewCover(key, result)
                });
            }
        }
        self.covers.evict(now);
        let playing = self
            .data
            .queue
            .current_track()
            .map(|track| track.id.clone());
        let hovered = selected
            .and_then(|row| rows.get(row))
            .filter(|row| Some(&row.key) != playing.as_ref());
        self.show_preview(hovered);
    }

    fn show_preview(&mut self, hovered: Option<&Hovered>) {
        let Some(item) = hovered else {
            self.data.preview = None;
            self.view.preview_cover = None;
            return;
        };
        if self.data.preview.as_ref().is_none_or(|p| p.key != item.key) {
            self.data.preview = Some(Preview {
                key: item.key.clone(),
                title: item.title.clone(),
                subtitle: item.subtitle.clone(),
            });
            self.view.preview_cover = None;
        }
        if self.view.preview_cover.is_none()
            && let Some(image) = self.covers.image(&item.key)
        {
            self.view.preview_cover = Some(self.picker.new_resize_protocol(image.clone()));
        }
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
                let result = api.lyrics(&id).await;
                Msg::Lyrics(id, result)
            });
        }
        if let Some(url) = track.cover_url.clone() {
            let (http, id) = (self.http.clone(), track.id.clone());
            self.spawn(async move {
                let result = art::fetch(&http, &url, art::COVER_SIDE).await;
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
            self.fetch_radio(seed, RadioMode::Autoplay);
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
            self.load_home();
            return;
        }
        self.data.auth = AuthStatus::LoggedIn;
        self.load_home();
        if self.data.view == View::Library {
            self.load_library();
        }
    }

    fn expire(&mut self) {
        if self.refresh == Refresh::Ready {
            self.refresh = Refresh::Running;
            self.data.auth = AuthStatus::Checking;
            let api = self.api.clone();
            self.spawn(async move { Msg::Refreshed(auth::refresh(&api).await) });
            return;
        }
        if self.refresh == Refresh::Running {
            return;
        }
        self.data.auth = AuthStatus::Expired;
        self.toast(
            ToastLevel::Error,
            "Session expired, press L to sign in again",
        );
    }

    fn on_refreshed(&mut self, result: Result<()>) {
        match result {
            Ok(()) => {
                self.refresh = Refresh::Ready;
                self.data.auth = AuthStatus::LoggedIn;
                self.load_home();
                if self.data.view == View::Library {
                    self.load_library();
                }
            }
            Err(error) => {
                self.refresh = Refresh::Spent;
                if error.downcast_ref::<auth::KeyringNeeded>().is_some() {
                    self.data.auth = AuthStatus::Expired;
                    self.open_account();
                    self.toast(
                        ToastLevel::Error,
                        "Session expired: pick your browser to refresh it (needs your keyring)",
                    );
                } else {
                    self.expire();
                }
            }
        }
    }

    fn login(&self, source: CookieSource) {
        let api = self.api.clone();
        self.spawn(async move {
            let result = async {
                let netscape = auth::extract(source, auth::KeyringAccess::Prompt).await?;
                auth::login(&api, &netscape).await
            }
            .await;
            Msg::Login(result)
        });
    }

    fn on_login(&mut self, result: Result<()>) {
        match result {
            Ok(()) => {
                self.refresh = Refresh::Ready;
                self.data.account = None;
                self.data.auth = AuthStatus::LoggedIn;
                self.load_home();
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
                log("login", &format!("{error:#}"));
                self.toast(ToastLevel::Error, format!("Couldn't sign in: {error}"));
            }
        }
    }

    fn logout(&mut self) {
        let api = self.api.clone();
        self.spawn(async move { Msg::SignedOut(api.deauthenticate().await) });
        let forgotten = auth::forget();
        self.data.account = None;
        self.data.auth = AuthStatus::LoggedOut;
        self.load_home();
        self.data.library = crate::state::LibraryState::default();
        self.view.library_list = ListState::default();
        match forgotten {
            Ok(()) => self.toast(ToastLevel::Info, "Signed out"),
            Err(error) => {
                log("delete saved cookies", &format!("{error:#}"));
                self.toast(
                    ToastLevel::Error,
                    "Signed out, but the saved cookies could not be deleted",
                );
            }
        }
    }

    fn load_home(&mut self) {
        self.data.home.loading = true;
        let (api, personal) = (self.api.clone(), self.data.auth == AuthStatus::LoggedIn);
        self.spawn(async move {
            let (listen_again, for_you, playlists) = tokio::join!(
                async {
                    if personal {
                        api.listen_again().await
                    } else {
                        Ok(Vec::new())
                    }
                },
                api.recommended(personal),
                async {
                    if personal {
                        api.saved_playlists().await
                    } else {
                        Ok(Vec::new())
                    }
                }
            );
            Msg::Home(HomeLoad {
                listen_again,
                for_you: for_you.map(|(label, tracks)| (label.to_owned(), tracks)),
                playlists,
            })
        });
    }

    fn load_library(&mut self) {
        let library = &mut self.data.library;
        library.items = None;
        library.more = More::Exhausted;
        self.library_pager = None;
        self.library_seq += 1;
        self.view.library_list.select(None);
        if self.data.auth != AuthStatus::LoggedIn {
            library.loading = false;
            return;
        }
        library.loading = true;
        let (api, section, seq) = (self.api.clone(), library.section, self.library_seq);
        self.spawn(async move {
            let result = api.library(section).await;
            let expired = result.as_ref().err().is_some_and(api::is_auth_error);
            Msg::Library {
                section,
                seq,
                result,
                expired,
            }
        });
    }

    fn on_library(&mut self, result: Result<Page>, expired: bool) {
        self.data.library.loading = false;
        match result {
            Ok(page) => {
                self.view
                    .library_list
                    .select((!page.results.is_empty()).then_some(0));
                self.data.library.more = Self::more_state(page.pager.is_some());
                self.library_pager = page.pager;
                self.data.library.items = Some(page.results);
            }
            Err(_) if expired => self.expire(),
            Err(error) => self.fail("load your library", &error),
        }
    }
}
