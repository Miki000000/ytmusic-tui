use color_eyre::Result;
use rustypipe::model::{AlbumItem, ArtistId, ArtistItem, MusicPlaylistItem, TrackItem};
use rustypipe::{client::RustyPipe, model::Thumbnail};
use std::time::Duration;

use crate::model::LibrarySection;
use crate::model::{Album, Artist, Collection, Playlist, SearchKind, SearchResults, Track};

const HTTP_UNAUTHORIZED: u16 = 401;
const HTTP_FORBIDDEN: u16 = 403;
const PLAYLIST_LIMIT: usize = 300;
const LIBRARY_LIMIT: usize = 200;

#[derive(Clone)]
pub struct Api {
    rp: RustyPipe,
}

impl std::fmt::Debug for Api {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Api").finish_non_exhaustive()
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

fn track(item: TrackItem, album: Option<(&str, &Option<String>)>) -> Track {
    let cover_url = largest(&item.cover).or_else(|| album.and_then(|(_, c)| c.clone()));
    Track {
        id: item.id,
        title: item.name,
        artists: names(&item.artists),
        album: item
            .album
            .map(|a| a.name)
            .or_else(|| album.map(|(n, _)| n.to_owned())),
        duration: item.duration.map(|s| Duration::from_secs(u64::from(s))),
        cover_url,
    }
}

fn tracks(items: Vec<TrackItem>, album: Option<(&str, &Option<String>)>) -> Vec<Track> {
    items.into_iter().map(|t| track(t, album)).collect()
}

fn album(album_item: AlbumItem) -> Album {
    Album {
        artists: names(&album_item.artists),
        cover_url: largest(&album_item.cover),
        id: album_item.id,
        title: album_item.name,
        year: album_item.year,
    }
}

fn artist(artist_item: ArtistItem) -> Artist {
    Artist {
        id: artist_item.id,
        name: artist_item.name,
        subscribers: artist_item.subscriber_count,
        cover_url: largest(&artist_item.avatar),
    }
}

fn playlist(playlist_item: MusicPlaylistItem) -> Playlist {
    Playlist {
        cover_url: largest(&playlist_item.thumbnail),
        id: playlist_item.id,
        title: playlist_item.name,
        owner: playlist_item.channel.map(|c| c.name),
        track_count: playlist_item.track_count,
    }
}

pub fn is_auth_error(error: &color_eyre::Report) -> bool {
    use rustypipe::error::Error;
    matches!(
        error.downcast_ref::<Error>(),
        Some(Error::Auth(_) | Error::HttpStatus(HTTP_UNAUTHORIZED | HTTP_FORBIDDEN, _))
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
        let client = self.rp.query();
        Ok(match kind {
            SearchKind::Songs => SearchResults::Songs(tracks(
                client.music_search_tracks(query).await?.items.items,
                None,
            )),
            SearchKind::Albums => SearchResults::Albums(
                client
                    .music_search_albums(query)
                    .await?
                    .items
                    .items
                    .into_iter()
                    .map(album)
                    .collect(),
            ),
            SearchKind::Artists => SearchResults::Artists(
                client
                    .music_search_artists(query)
                    .await?
                    .items
                    .items
                    .into_iter()
                    .map(artist)
                    .collect(),
            ),
            SearchKind::Playlists => SearchResults::Playlists(
                client
                    .music_search_playlists(query, false)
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
        let album_page = self.rp.query().music_album(id).await?;
        let cover_url = largest(&album_page.cover);
        let year = album_page
            .year
            .map_or_else(String::new, |y| format!(" · {y}"));
        Ok(Collection {
            subtitle: format!("Album · {}{year}", names(&album_page.artists)),
            tracks: tracks(album_page.tracks, Some((&album_page.name, &cover_url))),
            title: album_page.name,
            cover_url,
        })
    }

    pub async fn playlist(&self, id: &str, authenticated: bool) -> Result<Collection> {
        let query = if authenticated {
            self.rp.query().authenticated()
        } else {
            self.rp.query()
        };
        let mut playlist_page = query.music_playlist(id).await?;
        playlist_page
            .tracks
            .extend_limit(&query, PLAYLIST_LIMIT)
            .await?;
        let owner = playlist_page
            .channel
            .map_or_else(String::new, |c| format!(" · {}", c.name));
        Ok(Collection {
            subtitle: format!("Playlist{owner}"),
            cover_url: largest(&playlist_page.thumbnail),
            tracks: tracks(playlist_page.tracks.items, None),
            title: playlist_page.name,
        })
    }

    pub async fn artist(&self, id: &str) -> Result<Collection> {
        let artist_page = self.rp.query().music_artist(id, false).await?;
        let subs = artist_page
            .subscriber_count
            .map_or_else(String::new, |n| format!(" · {n} subscribers"));
        Ok(Collection {
            subtitle: format!("Artist{subs}"),
            cover_url: largest(&artist_page.header_image),
            tracks: tracks(artist_page.tracks, None),
            title: artist_page.name,
        })
    }

    pub async fn radio(&self, track_id: &str) -> Result<Vec<Track>> {
        let radio = self.rp.query().music_radio_track(track_id).await?;
        Ok(tracks(radio.items, None))
    }

    pub async fn lyrics(&self, track_id: &str) -> Result<Option<String>> {
        let query = self.rp.query();
        let Some(id) = query.music_details(track_id).await?.lyrics_id else {
            return Ok(None);
        };
        Ok(Some(query.music_lyrics(id).await?.body))
    }

    pub async fn recommended(&self, personal: bool) -> Result<(&'static str, Vec<Track>)> {
        if personal && let Ok(picks) = self.personal_picks().await {
            return Ok(picks);
        }
        let charts = self.rp.query().music_charts(None).await?;
        Ok(("Trending", tracks(charts.trending_tracks, None)))
    }

    async fn personal_picks(&self) -> Result<(&'static str, Vec<Track>)> {
        let query = self.rp.query();
        let history = query.music_history().await?;
        let seed = history
            .items
            .first()
            .ok_or_else(|| color_eyre::eyre::eyre!("empty history"))?;
        let radio = query.music_radio_track(&seed.item.id).await?;
        Ok(("Based on your history", tracks(radio.items, None)))
    }

    pub async fn authenticate(&self, netscape_cookies: &str) -> Result<()> {
        Ok(self.rp.user_auth_set_cookie_txt(netscape_cookies).await?)
    }

    pub async fn deauthenticate(&self) {
        drop(self.rp.user_auth_remove_cookie().await);
    }

    pub async fn library(&self, section: LibrarySection) -> Result<SearchResults> {
        let query = self.rp.query();
        Ok(match section {
            LibrarySection::Liked => {
                let mut liked = query.music_liked_tracks().await?;
                liked.tracks.extend_limit(&query, PLAYLIST_LIMIT).await?;
                SearchResults::Songs(tracks(liked.tracks.items, None))
            }
            LibrarySection::History => {
                let mut history = query.music_history().await?;
                history.extend_limit(&query, LIBRARY_LIMIT).await?;
                SearchResults::Songs(tracks(
                    history.items.into_iter().map(|i| i.item).collect(),
                    None,
                ))
            }
            LibrarySection::Playlists => {
                let mut saved = query.music_saved_playlists().await?;
                saved.extend_limit(&query, LIBRARY_LIMIT).await?;
                SearchResults::Playlists(saved.items.into_iter().map(playlist).collect())
            }
            LibrarySection::Albums => {
                let mut saved = query.music_saved_albums().await?;
                saved.extend_limit(&query, LIBRARY_LIMIT).await?;
                SearchResults::Albums(saved.items.into_iter().map(album).collect())
            }
            LibrarySection::Artists => {
                let mut saved = query.music_saved_artists().await?;
                saved.extend_limit(&query, LIBRARY_LIMIT).await?;
                SearchResults::Artists(saved.items.into_iter().map(artist).collect())
            }
        })
    }
}
