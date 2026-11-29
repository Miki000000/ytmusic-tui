use std::time::{Duration, Instant};

use ratatui::widgets::ListState;
use ratatui_image::protocol::StatefulProtocol;

use crate::model::{
    CookieSource, HomeSection, LibrarySection, Playlist, SearchKind, SearchResults, Track,
};

const DEFAULT_VOLUME: u8 = 80;
const RNG_SEED_MASK: u64 = 0x9E37_79B9_0000_0001;
const XORSHIFT_LEFT_A: u32 = 13;
const XORSHIFT_RIGHT: u32 = 7;
const XORSHIFT_LEFT_B: u32 = 17;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Home,
    Search,
    Browse,
    Queue,
    Lyrics,
    Library,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum More {
    #[default]
    Exhausted,
    Available,
    Loading,
}

#[derive(Debug, Default)]
pub struct SearchState {
    pub input: String,
    pub cursor: usize,
    pub editing: bool,
    pub kind: SearchKind,
    pub query: String,
    pub results: Option<SearchResults>,
    pub loading: bool,
    pub more: More,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PlaylistsFocus {
    #[default]
    List,
    Tracks,
}

#[derive(Debug)]
pub struct OpenPlaylist {
    pub title: String,
    pub tracks: Vec<Track>,
    pub more: More,
    pub loading: bool,
}

#[derive(Debug, Default)]
pub struct Home {
    pub section: HomeSection,
    pub listen_again: Vec<Track>,
    pub for_you: Vec<Track>,
    pub for_you_label: String,
    pub playlists: Vec<Playlist>,
    pub open: Option<OpenPlaylist>,
    pub focus: PlaylistsFocus,
    pub loading: bool,
}

impl Home {
    pub fn tracks(&self) -> &[Track] {
        match self.section {
            HomeSection::ListenAgain => &self.listen_again,
            HomeSection::ForYou => &self.for_you,
            HomeSection::Playlists => self.open.as_ref().map_or(&[], |open| &open.tracks),
        }
    }
}

#[derive(Debug, Default)]
pub struct BrowseState {
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
    pub tracks: Vec<Track>,
    pub loading: bool,
}

#[derive(Debug, Default)]
pub struct LibraryState {
    pub section: LibrarySection,
    pub items: Option<SearchResults>,
    pub loading: bool,
    pub more: More,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AuthStatus {
    #[default]
    LoggedOut,
    Checking,
    LoggedIn,
    Expired,
}

#[derive(Debug, Default)]
pub struct AccountPopup {
    pub busy: bool,
    pub sources: Vec<CookieSource>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advance {
    Manual,
    Auto,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mix {
    pub seed_id: String,
    pub title: String,
}

#[derive(Debug, Default)]
pub struct QueueState {
    pub tracks: Vec<Track>,
    pub current: Option<usize>,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub autoplay: bool,
    pub mix: Option<Mix>,
    history: Vec<usize>,
    rng: u64,
    /// Shuffle pick promised by `peek_next`, so a prefetched track is the one that plays.
    upcoming: Option<usize>,
}

impl QueueState {
    pub fn current_track(&self) -> Option<&Track> {
        self.current.and_then(|i| self.tracks.get(i))
    }

    pub fn set_current(&mut self, i: usize) {
        self.current = Some(i);
        if self.shuffle {
            if self.history.len() >= self.tracks.len() {
                self.history.clear();
            }
            if !self.history.contains(&i) {
                self.history.push(i);
            }
        }
    }

    pub fn reset_history(&mut self) {
        self.upcoming = None;
        self.history.clear();
        if self.shuffle {
            self.history.extend(self.current);
        }
    }

    fn rand(&mut self, bound: usize) -> usize {
        if self.rng == 0 {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.subsec_nanos());
            self.rng = u64::from(nanos) | RNG_SEED_MASK;
        }
        self.rng ^= self.rng << XORSHIFT_LEFT_A;
        self.rng ^= self.rng >> XORSHIFT_RIGHT;
        self.rng ^= self.rng << XORSHIFT_LEFT_B;
        usize::try_from(self.rng % u64::try_from(bound).unwrap_or(1)).unwrap_or(0)
    }

    pub fn next(&mut self, advance: Advance) -> Option<usize> {
        let len = self.tracks.len();
        if len == 0 {
            return None;
        }
        if advance == Advance::Auto && self.repeat == Repeat::One {
            return self.current.or(Some(0));
        }
        if self.shuffle {
            if let Some(promised) = self
                .upcoming
                .take()
                .filter(|promised| *promised < len && !self.history.contains(promised))
            {
                return Some(promised);
            }
            let mut pool: Vec<usize> = (0..len).filter(|i| !self.history.contains(i)).collect();
            if pool.is_empty() {
                if self.repeat == Repeat::Off {
                    return None;
                }
                pool = (0..len)
                    .filter(|&i| Some(i) != self.current || len == 1)
                    .collect();
            }
            let pick = self.rand(pool.len());
            return pool.get(pick).copied();
        }
        match self.current {
            Some(current) if current + 1 < len => Some(current + 1),
            Some(_) => (self.repeat != Repeat::Off).then_some(0),
            None => Some(0),
        }
    }

    pub fn peek_next(&mut self) -> Option<usize> {
        let next = self.next(Advance::Auto);
        self.upcoming = next.filter(|_| self.shuffle);
        next
    }

    pub fn prev(&mut self) -> Option<usize> {
        let len = self.tracks.len();
        if self.shuffle && self.history.len() >= 2 {
            self.history.truncate(self.history.len() - 1);
            return self.history.last().copied();
        }
        match self.current {
            _ if len == 0 => None,
            Some(current) if current > 0 => Some(current - 1),
            Some(_) if self.repeat != Repeat::Off => Some(len - 1),
            _ => Some(0),
        }
    }

    pub fn remove(&mut self, i: usize) -> bool {
        if i >= self.tracks.len() {
            return false;
        }
        drop(self.tracks.remove(i));
        let was_current = self.current == Some(i);
        self.current = match self.current {
            Some(current) if current == i => None,
            Some(current) if current > i => Some(current - 1),
            other => other,
        };
        self.reset_history();
        was_current
    }

    pub fn move_track(&mut self, i: usize, down: bool) -> Option<usize> {
        let j = if down { i + 1 } else { i.checked_sub(1)? };
        if i >= self.tracks.len() || j >= self.tracks.len() {
            return None;
        }
        self.tracks.swap(i, j);
        if self.current == Some(i) {
            self.current = Some(j);
        } else if self.current == Some(j) {
            self.current = Some(i);
        }
        self.reset_history();
        Some(j)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PlayStatus {
    #[default]
    Stopped,
    Loading,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy)]
pub struct Playback {
    pub status: PlayStatus,
    pub position: Duration,
    pub duration: Duration,
    pub volume: u8,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            status: PlayStatus::default(),
            position: Duration::ZERO,
            duration: Duration::ZERO,
            volume: DEFAULT_VOLUME,
        }
    }
}

#[derive(Debug, Default)]
pub struct LyricsState {
    pub track_id: Option<String>,
    pub text: Option<String>,
    pub loading: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    Info,
    Error,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub level: ToastLevel,
    pub since: Instant,
}

pub struct Preview {
    pub key: String,
    pub title: String,
    pub subtitle: String,
}

#[derive(Default)]
pub struct ViewState {
    pub search_list: ListState,
    pub home_list: ListState,
    pub home_playlists_list: ListState,
    pub home_tracks_list: ListState,
    pub browse_list: ListState,
    pub library_list: ListState,
    pub queue_list: ListState,
    pub account_list: ListState,
    pub lyrics_scroll: u16,
    pub cover: Option<StatefulProtocol>,
    pub preview_cover: Option<StatefulProtocol>,
}

#[derive(Default)]
pub struct Data {
    pub view: View,
    pub search: SearchState,
    pub browse: BrowseState,
    pub queue: QueueState,
    pub playback: Playback,
    pub lyrics: LyricsState,
    pub library: LibraryState,
    pub home: Home,
    pub auth: AuthStatus,
    pub account: Option<AccountPopup>,
    pub preview: Option<Preview>,
    pub spectrum: Vec<f32>,
    pub spectrum_live: bool,
    pub toast: Option<Toast>,
    pub show_help: bool,
    pub tick: u64,
}

impl std::fmt::Debug for Data {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Data")
            .field("view", &self.view)
            .field("search", &self.search)
            .field("queue", &self.queue)
            .field("playback", &self.playback)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue_of(len: usize) -> QueueState {
        let tracks = (0..len)
            .map(|i| Track {
                id: i.to_string(),
                title: String::new(),
                artists: String::new(),
                album: None,
                duration: None,
                cover_url: None,
            })
            .collect();
        let mut queue = QueueState {
            tracks,
            ..QueueState::default()
        };
        queue.set_current(0);
        queue
    }

    #[test]
    fn sequential_next_prev_and_repeat() {
        let mut queue = queue_of(3);
        assert_eq!(queue.next(Advance::Auto), Some(1));
        queue.set_current(2);
        assert_eq!(queue.next(Advance::Auto), None);
        queue.repeat = Repeat::All;
        assert_eq!(queue.next(Advance::Auto), Some(0));
        queue.repeat = Repeat::One;
        assert_eq!(queue.next(Advance::Auto), Some(2));
        assert_eq!(queue.next(Advance::Manual), Some(0));
        assert_eq!(queue.prev(), Some(1));
    }

    #[test]
    fn shuffle_visits_each_track_once_then_ends() {
        let mut queue = queue_of(4);
        queue.shuffle = true;
        queue.reset_history();
        let mut seen = vec![0];
        while let Some(i) = queue.next(Advance::Auto) {
            assert!(!seen.contains(&i), "track {i} repeated");
            queue.set_current(i);
            seen.push(i);
        }
        assert_eq!(seen.len(), 4, "every track visited");
        let last = seen.get(2).copied().unwrap_or_default();
        assert_eq!(queue.prev(), Some(last), "prev walks shuffle history");
        queue.repeat = Repeat::All;
        queue.set_current(last);
        assert!(
            queue.next(Advance::Auto).is_some(),
            "repeat-all keeps going"
        );
    }
}
