use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keyring {
    pub wallet_folder: &'static str,
    pub entry: &'static str,
    pub application: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CookieStore {
    Firefox { profile: PathBuf },
    Chromium { db: PathBuf, keyring: Keyring },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieSource {
    pub label: String,
    pub browser: String,
    pub store: CookieStore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artists: String,
    pub album: Option<String>,
    pub duration: Option<Duration>,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Album {
    pub id: String,
    pub title: String,
    pub artists: String,
    pub year: Option<u16>,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub subscribers: Option<u64>,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playlist {
    pub id: String,
    pub title: String,
    pub owner: Option<String>,
    pub track_count: Option<u64>,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SearchKind {
    #[default]
    Songs,
    Albums,
    Artists,
    Playlists,
}

impl SearchKind {
    pub const ALL: [Self; 4] = [Self::Songs, Self::Albums, Self::Artists, Self::Playlists];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Songs => "Songs",
            Self::Albums => "Albums",
            Self::Artists => "Artists",
            Self::Playlists => "Playlists",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchResults {
    Songs(Vec<Track>),
    Albums(Vec<Album>),
    Artists(Vec<Artist>),
    Playlists(Vec<Playlist>),
}

impl SearchResults {
    pub const fn len(&self) -> usize {
        match self {
            Self::Songs(items) => items.len(),
            Self::Albums(items) => items.len(),
            Self::Artists(items) => items.len(),
            Self::Playlists(items) => items.len(),
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn extend(&mut self, more: Self) {
        match (self, more) {
            (Self::Songs(items), Self::Songs(extra)) => items.extend(extra),
            (Self::Albums(items), Self::Albums(extra)) => items.extend(extra),
            (Self::Artists(items), Self::Artists(extra)) => items.extend(extra),
            (Self::Playlists(items), Self::Playlists(extra)) => items.extend(extra),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HomeSection {
    #[default]
    ListenAgain,
    ForYou,
    Playlists,
}

impl HomeSection {
    pub const ALL: [Self; 3] = [Self::ListenAgain, Self::ForYou, Self::Playlists];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ListenAgain => "Listen again",
            Self::ForYou => "For you",
            Self::Playlists => "Playlists",
        }
    }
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
