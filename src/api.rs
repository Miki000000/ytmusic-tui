use color_eyre::Result;
use rustypipe::client::ClientType;
use rustypipe::error::{Error, ExtractionError};
use rustypipe::model::paginator::Paginator;
use rustypipe::model::{
    AlbumItem, ArtistId, ArtistItem, HistoryItem, MusicPlaylistItem, TrackItem,
};
use rustypipe::{client::RustyPipe, model::Thumbnail};
use serde_json::{Value, json};
use std::time::Duration;

use crate::model::LibrarySection;
use crate::model::{Album, Artist, Collection, Playlist, SearchKind, SearchResults, Track};

const LIKED_MUSIC_ID: &str = "LM";
const HTTP_UNAUTHORIZED: u16 = 401;
const HTTP_FORBIDDEN: u16 = 403;
const HOME_BROWSE_ID: &str = "FEmusic_home";
const LISTEN_AGAIN_BROWSE_ID: &str = "FEmusic_listen_again";
const HOME_SECTIONS: &str = "/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents";
const PLAYLIST_LIMIT: usize = 300;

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

fn shelf_is_listen_again(shelf: &Value) -> bool {
    shelf
        .pointer("/header/musicCarouselShelfBasicHeaderRenderer/moreContentButton/buttonRenderer/navigationEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str)
        == Some(LISTEN_AGAIN_BROWSE_ID)
}

fn shelf_track(item: &Value) -> Option<Track> {
    let card = item.get("musicTwoRowItemRenderer")?;
    let id = card
        .pointer("/navigationEndpoint/watchEndpoint/videoId")?
        .as_str()?;
    let title = card.pointer("/title/runs/0/text")?.as_str()?;
    let runs = card.pointer("/subtitle/runs")?.as_array()?;
    let artists = runs
        .iter()
        .filter(|run| run.pointer("/navigationEndpoint/browseEndpoint").is_some())
        .filter_map(|run| run.get("text")?.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let cover_url = card
        .pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails")?
        .as_array()?
        .iter()
        .max_by_key(|thumb| thumb.get("width").and_then(Value::as_u64).unwrap_or(0))
        .and_then(|thumb| thumb.get("url")?.as_str())
        .map(str::to_owned);
    Some(Track {
        id: id.to_owned(),
        title: title.to_owned(),
        artists,
        album: None,
        duration: None,
        cover_url,
    })
}

fn listen_again_tracks(home: &Value) -> Vec<Track> {
    let Some(sections) = home.pointer(HOME_SECTIONS).and_then(Value::as_array) else {
        return Vec::new();
    };
    sections
        .iter()
        .filter_map(|section| section.get("musicCarouselShelfRenderer"))
        .find(|shelf| shelf_is_listen_again(shelf))
        .and_then(|shelf| shelf.get("contents")?.as_array())
        .map(|items| items.iter().filter_map(shelf_track).collect())
        .unwrap_or_default()
}

fn full_listen_again_tracks(page: &Value) -> Vec<Track> {
    page.pointer(HOME_SECTIONS)
        .and_then(|sections| sections.get(0)?.pointer("/gridRenderer/items")?.as_array())
        .map(|items| items.iter().filter_map(shelf_track).collect())
        .unwrap_or_default()
}

#[derive(Debug)]
pub enum Pager {
    Songs(Paginator<TrackItem>),
    History(Paginator<HistoryItem<TrackItem>>),
    Albums(Paginator<AlbumItem>),
    Artists(Paginator<ArtistItem>),
    Playlists(Paginator<MusicPlaylistItem>),
}

#[derive(Debug)]
pub struct Page {
    pub results: SearchResults,
    pub pager: Option<Pager>,
}

fn page_of<T, U>(
    mut page: Paginator<T>,
    convert: fn(T) -> U,
    wrap: fn(Vec<U>) -> SearchResults,
    pager: fn(Paginator<T>) -> Pager,
) -> Page {
    let items = std::mem::take(&mut page.items)
        .into_iter()
        .map(convert)
        .collect();
    Page {
        results: wrap(items),
        pager: page.ctoken.is_some().then(|| pager(page)),
    }
}

fn songs_page(page: Paginator<TrackItem>) -> Page {
    page_of(
        page,
        |item| track(item, None),
        SearchResults::Songs,
        Pager::Songs,
    )
}

pub fn is_auth_error(error: &color_eyre::Report) -> bool {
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

    pub async fn search(&self, kind: SearchKind, query: &str) -> Result<Page> {
        let client = self.rp.query();
        Ok(match kind {
            SearchKind::Songs => songs_page(client.music_search_tracks(query).await?.items),
            SearchKind::Albums => page_of(
                client.music_search_albums(query).await?.items,
                album,
                SearchResults::Albums,
                Pager::Albums,
            ),
            SearchKind::Artists => page_of(
                client.music_search_artists(query).await?.items,
                artist,
                SearchResults::Artists,
                Pager::Artists,
            ),
            SearchKind::Playlists => page_of(
                client.music_search_playlists(query, false).await?.items,
                playlist,
                SearchResults::Playlists,
                Pager::Playlists,
            ),
        })
    }

    pub async fn more(&self, pager: Pager) -> Result<Option<Page>> {
        let query = self.rp.query();
        Ok(match pager {
            Pager::Songs(page) => page.next(&query).await?.map(songs_page),
            Pager::History(page) => page.next(&query).await?.map(|next| {
                page_of(
                    next,
                    |entry| track(entry.item, None),
                    SearchResults::Songs,
                    Pager::History,
                )
            }),
            Pager::Albums(page) => page
                .next(&query)
                .await?
                .map(|next| page_of(next, album, SearchResults::Albums, Pager::Albums)),
            Pager::Artists(page) => page
                .next(&query)
                .await?
                .map(|next| page_of(next, artist, SearchResults::Artists, Pager::Artists)),
            Pager::Playlists(page) => page
                .next(&query)
                .await?
                .map(|next| page_of(next, playlist, SearchResults::Playlists, Pager::Playlists)),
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
        match query.music_lyrics(id).await {
            Ok(lyrics) => Ok(Some(lyrics.body)),
            Err(Error::Extraction(ExtractionError::NotFound { .. })) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    async fn browse_raw(&self, browse_id: &str) -> Result<Value> {
        let raw = self
            .rp
            .query()
            .authenticated()
            .raw(
                ClientType::DesktopMusic,
                "browse",
                &json!({ "browseId": browse_id }),
            )
            .await?;
        Ok(serde_json::from_str(&raw)?)
    }

    /// The shelf's own "more" page has every item; the home shelf is the fallback when it is unavailable.
    pub async fn listen_again(&self) -> Result<Vec<Track>> {
        if let Ok(page) = self.browse_raw(LISTEN_AGAIN_BROWSE_ID).await {
            let tracks = full_listen_again_tracks(&page);
            if !tracks.is_empty() {
                return Ok(tracks);
            }
        }
        Ok(listen_again_tracks(&self.browse_raw(HOME_BROWSE_ID).await?))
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

    pub async fn deauthenticate(&self) -> Result<()> {
        Ok(self.rp.user_auth_remove_cookie().await?)
    }

    pub async fn saved_playlists(&self) -> Result<Vec<Playlist>> {
        let mut page = self.library(LibrarySection::Playlists).await?;
        let mut playlists = Vec::new();
        loop {
            if let SearchResults::Playlists(items) = page.results {
                playlists.extend(items);
            }
            let Some(pager) = page.pager else {
                break;
            };
            let Some(next) = self.more(pager).await? else {
                break;
            };
            page = next;
        }
        let liked = playlists
            .iter()
            .position(|item| item.id == LIKED_MUSIC_ID)
            .map_or_else(
                || Playlist {
                    id: LIKED_MUSIC_ID.to_owned(),
                    title: "Liked Music".to_owned(),
                    owner: None,
                    track_count: None,
                    cover_url: None,
                },
                |at| playlists.remove(at),
            );
        playlists.insert(0, liked);
        Ok(playlists)
    }

    pub async fn open_playlist(&self, id: &str) -> Result<Page> {
        if id == LIKED_MUSIC_ID {
            return self.library(LibrarySection::Liked).await;
        }
        let playlist_page = self.rp.query().authenticated().music_playlist(id).await?;
        Ok(songs_page(playlist_page.tracks))
    }

    pub async fn library(&self, section: LibrarySection) -> Result<Page> {
        let query = self.rp.query();
        Ok(match section {
            LibrarySection::Liked => songs_page(query.music_liked_tracks().await?.tracks),
            LibrarySection::History => page_of(
                query.music_history().await?,
                |entry| track(entry.item, None),
                SearchResults::Songs,
                Pager::History,
            ),
            LibrarySection::Playlists => page_of(
                query.music_saved_playlists().await?,
                playlist,
                SearchResults::Playlists,
                Pager::Playlists,
            ),
            LibrarySection::Albums => page_of(
                query.music_saved_albums().await?,
                album,
                SearchResults::Albums,
                Pager::Albums,
            ),
            LibrarySection::Artists => page_of(
                query.music_saved_artists().await?,
                artist,
                SearchResults::Artists,
                Pager::Artists,
            ),
        })
    }
}
