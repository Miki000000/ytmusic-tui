use color_eyre::Result;
use rustypipe::model::{AlbumItem, ArtistId, ArtistItem, MusicPlaylistItem, TrackItem};
use rustypipe::{client::RustyPipe, model::Thumbnail};
use std::time::Duration;

use crate::model::{Album, Artist, Collection, Playlist, SearchKind, SearchResults, Track};
use crate::state::LibrarySection;

const PLAYLIST_LIMIT: usize = 300;
const LIBRARY_LIMIT: usize = 200;

#[derive(Clone)]
pub struct Api {
    rp: RustyPipe,
}

impl std::fmt::Debug for Api {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Api").finish_non_exhaustive()
    }
}

fn largest(thumbs: &[Thumbnail]) -> Option<String> {
    thumbs
        .iter()
        .max_by_key(|t| u64::from(t.width) * u64::from(t.height))
        .map(|t| t.url.clone())
}

fn names(artists: &[ArtistId]) -> String {
    artists
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn track(t: TrackItem, album: Option<(&str, &Option<String>)>) -> Track {
    let cover_url = largest(&t.cover).or_else(|| album.and_then(|(_, c)| c.clone()));
    Track {
        id: t.id,
        title: t.name,
        artists: names(&t.artists),
        album: t
            .album
            .map(|a| a.name)
            .or_else(|| album.map(|(n, _)| n.to_owned())),
        duration: t.duration.map(|s| Duration::from_secs(u64::from(s))),
        cover_url,
    }
}

fn tracks(items: Vec<TrackItem>, album: Option<(&str, &Option<String>)>) -> Vec<Track> {
    items.into_iter().map(|t| track(t, album)).collect()
}

fn album(a: AlbumItem) -> Album {
    Album {
        artists: names(&a.artists),
        cover_url: largest(&a.cover),
        id: a.id,
        title: a.name,
        year: a.year,
    }
}

fn artist(a: ArtistItem) -> Artist {
    Artist {
        id: a.id,
        name: a.name,
        subscribers: a.subscriber_count,
    }
}

fn playlist(p: MusicPlaylistItem) -> Playlist {
    Playlist {
        cover_url: largest(&p.thumbnail),
        id: p.id,
        title: p.name,
        owner: p.channel.map(|c| c.name),
        track_count: p.track_count,
    }
}

pub fn is_auth_error(e: &color_eyre::Report) -> bool {
    use rustypipe::error::Error;
    matches!(
        e.downcast_ref::<Error>(),
        Some(Error::Auth(_) | Error::HttpStatus(401 | 403, _))
    )
}

impl Api {
    pub fn new() -> Result<Self> {
        let mut builder = RustyPipe::builder();
        builder = match dirs::config_dir() {
            Some(dir) => builder.storage_dir(dir.join("ytmusic-tui")),
            None => builder.no_storage(),
        };
        Ok(Self {
            rp: builder.build()?,
        })
    }

    pub async fn search(&self, kind: SearchKind, query: &str) -> Result<SearchResults> {
        let q = self.rp.query();
        Ok(match kind {
            SearchKind::Songs => SearchResults::Songs(tracks(
                q.music_search_tracks(query).await?.items.items,
                None,
            )),
            SearchKind::Albums => SearchResults::Albums(
                q.music_search_albums(query)
                    .await?
                    .items
                    .items
                    .into_iter()
                    .map(album)
                    .collect(),
            ),
            SearchKind::Artists => SearchResults::Artists(
                q.music_search_artists(query)
                    .await?
                    .items
                    .items
                    .into_iter()
                    .map(artist)
                    .collect(),
            ),
            SearchKind::Playlists => SearchResults::Playlists(
                q.music_search_playlists(query, false)
                    .await?
                    .items
                    .items
                    .into_iter()
                    .map(playlist)
                    .collect(),
            ),
        })
    }

    pub async fn album(&self, id: &str) -> Result<Collection> {
        let a = self.rp.query().music_album(id).await?;
        let cover_url = largest(&a.cover);
        let year = a.year.map_or_else(String::new, |y| format!(" · {y}"));
        Ok(Collection {
            subtitle: format!("Album · {}{year}", names(&a.artists)),
            tracks: tracks(a.tracks, Some((&a.name, &cover_url))),
            title: a.name,
            cover_url,
        })
    }

    pub async fn playlist(&self, id: &str, authenticated: bool) -> Result<Collection> {
        let q = if authenticated {
            self.rp.query().authenticated()
        } else {
            self.rp.query()
        };
        let mut p = q.music_playlist(id).await?;
        p.tracks.extend_limit(&q, PLAYLIST_LIMIT).await?;
        let owner = p
            .channel
            .map_or_else(String::new, |c| format!(" · {}", c.name));
        Ok(Collection {
            subtitle: format!("Playlist{owner}"),
            cover_url: largest(&p.thumbnail),
            tracks: tracks(p.tracks.items, None),
            title: p.name,
        })
    }

    pub async fn artist(&self, id: &str) -> Result<Collection> {
        let a = self.rp.query().music_artist(id, false).await?;
        let subs = a
            .subscriber_count
            .map_or_else(String::new, |n| format!(" · {n} subscribers"));
        Ok(Collection {
            subtitle: format!("Artist{subs}"),
            cover_url: largest(&a.header_image),
            tracks: tracks(a.tracks, None),
            title: a.name,
        })
    }

    pub async fn radio(&self, track_id: &str) -> Result<Vec<Track>> {
        let r = self.rp.query().music_radio_track(track_id).await?;
        Ok(tracks(r.items, None))
    }

    pub async fn lyrics(&self, track_id: &str) -> Result<Option<String>> {
        let q = self.rp.query();
        let Some(id) = q.music_details(track_id).await?.lyrics_id else {
            return Ok(None);
        };
        Ok(Some(q.music_lyrics(id).await?.body))
    }

    pub async fn recommended(&self, personal: bool) -> Result<(&'static str, Vec<Track>)> {
        if personal && let Ok(picks) = self.personal_picks().await {
            return Ok(picks);
        }
        let charts = self.rp.query().music_charts(None).await?;
        Ok(("Trending", tracks(charts.trending_tracks, None)))
    }

    async fn personal_picks(&self) -> Result<(&'static str, Vec<Track>)> {
        let q = self.rp.query();
        let history = q.music_history().await?;
        let seed = history
            .items
            .first()
            .ok_or_else(|| color_eyre::eyre::eyre!("empty history"))?;
        let radio = q.music_radio_track(&seed.item.id).await?;
        Ok(("Based on your history", tracks(radio.items, None)))
    }

    pub async fn authenticate(&self, netscape_cookies: &str) -> Result<()> {
        Ok(self.rp.user_auth_set_cookie_txt(netscape_cookies).await?)
    }

    pub async fn deauthenticate(&self) {
        drop(self.rp.user_auth_remove_cookie().await);
    }

    pub async fn library(&self, section: LibrarySection) -> Result<SearchResults> {
        let q = self.rp.query();
        Ok(match section {
            LibrarySection::Liked => {
                let mut p = q.music_liked_tracks().await?;
                p.tracks.extend_limit(&q, PLAYLIST_LIMIT).await?;
                SearchResults::Songs(tracks(p.tracks.items, None))
            }
            LibrarySection::History => {
                let mut h = q.music_history().await?;
                h.extend_limit(&q, LIBRARY_LIMIT).await?;
                SearchResults::Songs(tracks(h.items.into_iter().map(|i| i.item).collect(), None))
            }
            LibrarySection::Playlists => {
                let mut p = q.music_saved_playlists().await?;
                p.extend_limit(&q, LIBRARY_LIMIT).await?;
                SearchResults::Playlists(p.items.into_iter().map(playlist).collect())
            }
            LibrarySection::Albums => {
                let mut p = q.music_saved_albums().await?;
                p.extend_limit(&q, LIBRARY_LIMIT).await?;
                SearchResults::Albums(p.items.into_iter().map(album).collect())
            }
            LibrarySection::Artists => {
                let mut p = q.music_saved_artists().await?;
                p.extend_limit(&q, LIBRARY_LIMIT).await?;
                SearchResults::Artists(p.items.into_iter().map(artist).collect())
            }
        })
    }
}
