//! The renderer may only mutate `ListState`s, scroll offsets and `cover` while drawing.

use std::time::{Duration, Instant};

use ratatui::widgets::ListState;
use ratatui_image::protocol::StatefulProtocol;

use crate::model::{CookieSource, SearchKind, SearchResults, Track};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Search,
    /// Tracks of an opened album / playlist / artist.
    Browse,
    Queue,
    Lyrics,
    Library,
}

#[derive(Debug, Default)]
pub struct SearchState {
    pub input: String,
    /// Char index into `input`, not a byte offset.
    pub cursor: usize,
    pub editing: bool,
    pub kind: SearchKind,
    /// Last submitted query, as opposed to `input` which is still being typed.
    pub query: String,
    pub results: Option<SearchResults>,
    pub list: ListState,
    pub loading: bool,
}

#[derive(Debug, Default)]
pub struct Recommended {
    /// Names the source, e.g. "Based on your history" or "Trending".
    pub label: String,
    pub tracks: Vec<Track>,
    pub list: ListState,
    pub loading: bool,
}

#[derive(Debug, Default)]
pub struct BrowseState {
    pub title: String,
    /// e.g. "Album · Daft Punk · 2013".
    pub subtitle: String,
    pub cover_url: Option<String>,
    pub tracks: Vec<Track>,
    pub list: ListState,
    pub loading: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LibrarySection {
    #[default]
    Liked,
    History,
    Playlists,
    Albums,
    Artists,
}

impl LibrarySection {
    pub const ALL: [Self; 5] = [
        Self::Liked,
        Self::History,
        Self::Playlists,
        Self::Albums,
        Self::Artists,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Liked => "Liked",
            Self::History => "History",
            Self::Playlists => "Playlists",
            Self::Albums => "Albums",
            Self::Artists => "Artists",
        }
    }
}

#[derive(Debug, Default)]
pub struct LibraryState {
    pub section: LibrarySection,
    pub items: Option<SearchResults>,
    pub list: ListState,
    pub loading: bool,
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
    pub list: ListState,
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

#[derive(Debug, Default)]
pub struct QueueState {
    pub tracks: Vec<Track>,
    pub current: Option<usize>,
    pub list: ListState,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// Append radio tracks when the queue runs out.
    pub autoplay: bool,
    /// Shuffle play order of the current pass; always ends with `current`.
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

    fn rand(&mut self, n: usize) -> usize {
        if self.rng == 0 {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.subsec_nanos());
            self.rng = u64::from(nanos) | 0x9E37_79B9_0000_0001;
        }
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        usize::try_from(self.rng % u64::try_from(n).unwrap_or(1)).unwrap_or(0)
    }

    /// `auto` = the track ended on its own (`Repeat::One` replays it).
    pub fn next(&mut self, auto: bool) -> Option<usize> {
        let len = self.tracks.len();
        if len == 0 {
            return None;
        }
        if auto && self.repeat == Repeat::One {
            return self.current.or(Some(0));
        }
        if self.shuffle {
            if let Some(u) = self
                .upcoming
                .take()
                .filter(|u| *u < len && !self.history.contains(u))
            {
                return Some(u);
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
            let k = self.rand(pool.len());
            return pool.get(k).copied();
        }
        match self.current {
            Some(c) if c + 1 < len => Some(c + 1),
            Some(_) => (self.repeat != Repeat::Off).then_some(0),
            None => Some(0),
        }
    }

    pub fn peek_next(&mut self) -> Option<usize> {
        let next = self.next(true);
        self.upcoming = next.filter(|_| self.shuffle);
        next
    }

    pub fn prev(&mut self) -> Option<usize> {
        let len = self.tracks.len();
        if self.shuffle && self.history.len() >= 2 {
            self.history.pop();
            return self.history.last().copied();
        }
        match self.current {
            _ if len == 0 => None,
            Some(c) if c > 0 => Some(c - 1),
            Some(_) if self.repeat != Repeat::Off => Some(len - 1),
            _ => Some(0),
        }
    }

    /// Returns whether the removed track was the current one (`current` is then `None`).
    pub fn remove(&mut self, i: usize) -> bool {
        if i >= self.tracks.len() {
            return false;
        }
        self.tracks.remove(i);
        let was_current = self.current == Some(i);
        self.current = match self.current {
            Some(c) if c == i => None,
            Some(c) if c > i => Some(c - 1),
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
    /// Resolving / buffering the stream.
    Loading,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy)]
pub struct Playback {
    pub status: PlayStatus,
    pub position: Duration,
    pub duration: Duration,
    /// 0..=100.
    pub volume: u8,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            status: PlayStatus::default(),
            position: Duration::ZERO,
            duration: Duration::ZERO,
            volume: 80,
        }
    }
}

#[derive(Debug, Default)]
pub struct LyricsState {
    pub track_id: Option<String>,
    /// `None` = the track has no lyrics.
    pub text: Option<String>,
    pub scroll: u16,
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

#[derive(Default)]
pub struct State {
    pub view: View,
    pub search: SearchState,
    pub browse: BrowseState,
    pub queue: QueueState,
    pub playback: Playback,
    pub lyrics: LyricsState,
    pub library: LibraryState,
    pub recommended: Recommended,
    pub auth: AuthStatus,
    pub account: Option<AccountPopup>,
    pub cover: Option<StatefulProtocol>,
    /// 0.0..=1.0 per band, low to high frequency; refreshed every frame.
    pub spectrum: Vec<f32>,
    /// `false` when audio capture is unavailable and `spectrum` is synthetic.
    pub spectrum_live: bool,
    pub toast: Option<Toast>,
    pub show_help: bool,
    pub tick: u64,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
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

    fn queue(n: usize) -> QueueState {
        let tracks = (0..n)
            .map(|i| Track {
                id: i.to_string(),
                title: String::new(),
                artists: String::new(),
                album: None,
                duration: None,
                cover_url: None,
            })
            .collect();
        let mut q = QueueState {
            tracks,
            ..QueueState::default()
        };
        q.set_current(0);
        q
    }

    #[test]
    fn sequential_next_prev_and_repeat() {
        let mut q = queue(3);
        assert_eq!(q.next(true), Some(1));
        q.set_current(2);
        assert_eq!(q.next(true), None);
        q.repeat = Repeat::All;
        assert_eq!(q.next(true), Some(0));
        q.repeat = Repeat::One;
        assert_eq!(q.next(true), Some(2));
        assert_eq!(q.next(false), Some(0));
        assert_eq!(q.prev(), Some(1));
    }

    #[test]
    fn shuffle_visits_each_track_once_then_ends() {
        let mut q = queue(4);
        q.shuffle = true;
        q.reset_history();
        let mut seen = vec![0];
        while let Some(i) = q.next(true) {
            assert!(!seen.contains(&i));
            q.set_current(i);
            seen.push(i);
        }
        assert_eq!(seen.len(), 4);
        let last = seen[2];
        assert_eq!(q.prev(), Some(last));
        q.repeat = Repeat::All;
        q.set_current(last);
        assert!(q.next(true).is_some());
    }
}
