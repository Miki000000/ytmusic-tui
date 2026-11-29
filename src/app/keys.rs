use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::widgets::ListState;

use super::{App, Direction, Edge, Hovered, QueueMode, RadioMode, ResultsFrom, Source};
use crate::model::{LibrarySection, SearchKind, SearchResults, Track};
use crate::state::{AccountPopup, Advance, AuthStatus, Repeat, ToastLevel, View};

const SEEK_SECS: i32 = 5;
const VOLUME_STEP: u8 = 5;
const VOLUME_MAX: u8 = 100;

const fn cycled(index: usize, len: usize, direction: Direction) -> usize {
    match direction {
        Direction::Forward => (index + 1) % len,
        Direction::Backward => (index + len - 1) % len,
    }
}

fn step(list: &mut ListState, len: usize, direction: Direction) {
    if len == 0 {
        return;
    }
    let next = match (list.selected(), direction) {
        (None, _) => 0,
        (Some(i), Direction::Forward) => (i + 1).min(len - 1),
        (Some(i), Direction::Backward) => i.saturating_sub(1),
    };
    list.select(Some(next));
}

fn byte_index(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(i, _)| i)
}

fn remove_char(text: &mut String, chars: usize) {
    text.replace_range(byte_index(text, chars)..byte_index(text, chars + 1), "");
}

impl App {
    pub(super) fn on_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
        } else if self.data.search.editing {
            self.on_search_key(key.code);
        } else if self.data.account.is_some() {
            self.on_account_key(key.code);
        } else if self.data.show_help {
            self.data.show_help = false;
        } else {
            self.on_command(key.code);
        }
    }

    fn on_search_key(&mut self, code: KeyCode) {
        let search = &mut self.data.search;
        let len = search.input.chars().count();
        match code {
            KeyCode::Esc => search.editing = false,
            KeyCode::Enter => self.search(),
            KeyCode::Tab => self.cycle_kind(Direction::Forward),
            KeyCode::BackTab => self.cycle_kind(Direction::Backward),
            KeyCode::Char(typed) => {
                search
                    .input
                    .insert(byte_index(&search.input, search.cursor), typed);
                search.cursor += 1;
            }
            KeyCode::Backspace if search.cursor > 0 => {
                remove_char(&mut search.input, search.cursor - 1);
                search.cursor -= 1;
            }
            KeyCode::Delete if search.cursor < len => {
                remove_char(&mut search.input, search.cursor);
            }
            KeyCode::Left => search.cursor = search.cursor.saturating_sub(1),
            KeyCode::Right => search.cursor = (search.cursor + 1).min(len),
            KeyCode::Home => search.cursor = 0,
            KeyCode::End => search.cursor = len,
            KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Insert
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::F(_)
            | KeyCode::Null
            | KeyCode::CapsLock
            | KeyCode::ScrollLock
            | KeyCode::NumLock
            | KeyCode::PrintScreen
            | KeyCode::Pause
            | KeyCode::Menu
            | KeyCode::KeypadBegin
            | KeyCode::Media(_)
            | KeyCode::Modifier(_)
            | KeyCode::Backspace
            | KeyCode::Delete => {}
        }
    }

    fn cycle_kind(&mut self, direction: Direction) {
        let all = SearchKind::ALL;
        let current = all
            .iter()
            .position(|kind| *kind == self.data.search.kind)
            .unwrap_or(0);
        if let Some(kind) = all.get(cycled(current, all.len(), direction)) {
            self.data.search.kind = *kind;
        }
        if !self.data.search.query.is_empty() {
            self.data.search.input.clone_from(&self.data.search.query);
            self.search();
        }
    }

    fn on_command(&mut self, code: KeyCode) {
        let library = self.data.view == View::Library;
        match code {
            KeyCode::Char(typed) => self.on_char(typed),
            KeyCode::Tab if library => self.cycle_section(Direction::Forward),
            KeyCode::BackTab if library => self.cycle_section(Direction::Backward),
            KeyCode::Tab => self.cycle_kind(Direction::Forward),
            KeyCode::BackTab => self.cycle_kind(Direction::Backward),
            KeyCode::Down => self.move_selection(Direction::Forward),
            KeyCode::Up => self.move_selection(Direction::Backward),
            KeyCode::Enter => self.activate(),
            KeyCode::Esc | KeyCode::Backspace => self.back(),
            KeyCode::Left => self.seek(-SEEK_SECS),
            KeyCode::Right => self.seek(SEEK_SECS),
            KeyCode::Home
            | KeyCode::End
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Delete
            | KeyCode::Insert
            | KeyCode::F(_)
            | KeyCode::Null
            | KeyCode::CapsLock
            | KeyCode::ScrollLock
            | KeyCode::NumLock
            | KeyCode::PrintScreen
            | KeyCode::Pause
            | KeyCode::Menu
            | KeyCode::KeypadBegin
            | KeyCode::Media(_)
            | KeyCode::Modifier(_) => {}
        }
    }

    fn on_char(&mut self, typed: char) {
        match typed {
            'q' => self.quit = true,
            '?' => self.data.show_help = true,
            '/' => self.focus_search(),
            '1' => self.data.view = View::Search,
            '2' => self.data.view = View::Queue,
            '3' => self.data.view = View::Lyrics,
            '4' => self.open_library(),
            'L' => self.open_account(),
            'j' => self.move_selection(Direction::Forward),
            'k' => self.move_selection(Direction::Backward),
            'g' => self.jump(Edge::Top),
            'G' => self.jump(Edge::Bottom),
            'a' => self.add_selected(),
            'A' => self.add_all(),
            ' ' => self.toggle_pause(),
            'n' => self.advance(Advance::Manual),
            'p' => self.previous(),
            '+' | '=' => self.volume(Direction::Forward),
            '-' => self.volume(Direction::Backward),
            's' => self.toggle_shuffle(),
            'r' => self.cycle_repeat(),
            'R' => self.radio_from_selection(),
            'o' => self.data.queue.autoplay = !self.data.queue.autoplay,
            'd' => self.remove_selected(),
            'J' => self.move_selected(Direction::Forward),
            'K' => self.move_selected(Direction::Backward),
            _ => {}
        }
    }

    fn back(&mut self) {
        let data = &mut self.data;
        if data.view == View::Browse {
            data.view = self.origin;
        } else if data.view == View::Search && data.search.results.is_some() {
            data.search.results = None;
        } else {
            data.view = View::Search;
        }
    }

    fn focus_search(&mut self) {
        let data = &mut self.data;
        data.view = View::Search;
        data.search.editing = true;
        data.search.cursor = data.search.input.chars().count();
    }

    fn open_library(&mut self) {
        self.data.view = View::Library;
        if self.data.library.items.is_none() && !self.data.library.loading {
            self.load_library();
        }
    }

    fn toggle_shuffle(&mut self) {
        let queue = &mut self.data.queue;
        queue.shuffle = !queue.shuffle;
        queue.reset_history();
    }

    fn open_account(&mut self) {
        self.view.account_list = ListState::default().with_selected(Some(0));
        self.data.account = Some(AccountPopup {
            busy: false,
            sources: crate::browsers::detect(),
        });
    }

    const fn cycle_repeat(&mut self) {
        let queue = &mut self.data.queue;
        queue.repeat = match queue.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
    }

    fn radio_from_selection(&mut self) {
        if let Some(seed) = self
            .selected_track()
            .or_else(|| self.data.queue.current_track().cloned())
        {
            self.start_radio(seed, RadioMode::Replace);
        }
    }

    fn seek(&self, secs: i32) {
        if let Some(player) = &self.player {
            player.seek(secs);
        }
    }

    fn volume(&mut self, direction: Direction) {
        let level = &mut self.data.playback.volume;
        *level = match direction {
            Direction::Forward => (*level + VOLUME_STEP).min(VOLUME_MAX),
            Direction::Backward => level.saturating_sub(VOLUME_STEP),
        };
        if let Some(player) = &self.player {
            player.set_volume(*level);
        }
    }

    fn move_selection(&mut self, direction: Direction) {
        let (data, view) = (&self.data, &mut self.view);
        match data.view {
            View::Search if data.search.results.is_none() => step(
                &mut view.recommended_list,
                data.recommended.tracks.len(),
                direction,
            ),
            View::Search => step(
                &mut view.search_list,
                data.search.results.as_ref().map_or(0, SearchResults::len),
                direction,
            ),
            View::Library => step(
                &mut view.library_list,
                data.library.items.as_ref().map_or(0, SearchResults::len),
                direction,
            ),
            View::Browse => step(&mut view.browse_list, data.browse.tracks.len(), direction),
            View::Queue => step(&mut view.queue_list, data.queue.tracks.len(), direction),
            View::Lyrics => {
                view.lyrics_scroll = match direction {
                    Direction::Forward => view.lyrics_scroll.saturating_add(1),
                    Direction::Backward => view.lyrics_scroll.saturating_sub(1),
                };
            }
        }
    }

    fn jump(&mut self, edge: Edge) {
        let (data, view) = (&self.data, &mut self.view);
        let (list, len) = match data.view {
            View::Search if data.search.results.is_none() => {
                (&mut view.recommended_list, data.recommended.tracks.len())
            }
            View::Search => (
                &mut view.search_list,
                data.search.results.as_ref().map_or(0, SearchResults::len),
            ),
            View::Library => (
                &mut view.library_list,
                data.library.items.as_ref().map_or(0, SearchResults::len),
            ),
            View::Browse => (&mut view.browse_list, data.browse.tracks.len()),
            View::Queue => (&mut view.queue_list, data.queue.tracks.len()),
            View::Lyrics => {
                view.lyrics_scroll = if edge == Edge::Bottom { u16::MAX } else { 0 };
                return;
            }
        };
        list.select((len > 0).then(|| if edge == Edge::Bottom { len - 1 } else { 0 }));
    }

    pub(super) fn selected_track(&self) -> Option<Track> {
        let (data, view) = (&self.data, &self.view);
        match data.view {
            View::Search if data.search.results.is_none() => data
                .recommended
                .tracks
                .get(view.recommended_list.selected()?)
                .cloned(),
            View::Search => match (&data.search.results, view.search_list.selected()) {
                (Some(SearchResults::Songs(songs)), Some(i)) => songs.get(i).cloned(),
                _ => None,
            },
            View::Library => match (&data.library.items, view.library_list.selected()) {
                (Some(SearchResults::Songs(songs)), Some(i)) => songs.get(i).cloned(),
                _ => None,
            },
            View::Browse => data
                .browse
                .tracks
                .get(view.browse_list.selected()?)
                .cloned(),
            View::Queue => data.queue.tracks.get(view.queue_list.selected()?).cloned(),
            View::Lyrics => None,
        }
    }

    pub(super) fn hovered(&self) -> Option<Hovered> {
        let (data, view) = (&self.data, &self.view);
        let (results, i) = match data.view {
            View::Search => (data.search.results.as_ref(), view.search_list.selected()),
            View::Library => (data.library.items.as_ref(), view.library_list.selected()),
            View::Lyrics => return None,
            View::Browse | View::Queue => return self.selected_track().map(Hovered::from),
        };
        let Some(results) = results else {
            return self.selected_track().map(Hovered::from);
        };
        let i = i?;
        match results {
            SearchResults::Songs(songs) => songs.get(i).cloned().map(Hovered::from),
            SearchResults::Albums(albums) => albums.get(i).map(|album| Hovered {
                key: album.id.clone(),
                title: album.title.clone(),
                subtitle: album.artists.clone(),
                cover_url: album.cover_url.clone(),
            }),
            SearchResults::Artists(artists) => artists.get(i).map(|artist| Hovered {
                key: artist.id.clone(),
                title: artist.name.clone(),
                subtitle: artist
                    .subscribers
                    .map_or_else(String::new, |count| format!("{count} subscribers")),
                cover_url: artist.cover_url.clone(),
            }),
            SearchResults::Playlists(playlists) => playlists.get(i).map(|playlist| Hovered {
                key: playlist.id.clone(),
                title: playlist.title.clone(),
                subtitle: playlist.owner.clone().unwrap_or_default(),
                cover_url: playlist.cover_url.clone(),
            }),
        }
    }

    fn activate(&mut self) {
        match self.data.view {
            View::Search if self.data.search.results.is_none() => {
                let Some(i) = self.view.recommended_list.selected() else {
                    return;
                };
                let songs = self.data.recommended.tracks.clone();
                self.play_song(songs, i, QueueMode::Replace);
            }
            View::Search => self.activate_result(ResultsFrom::Search),
            View::Library => self.activate_result(ResultsFrom::Library),
            View::Browse => {
                let Some(i) = self.view.browse_list.selected() else {
                    return;
                };
                self.data.queue.tracks.clone_from(&self.data.browse.tracks);
                self.data.queue.reset_history();
                self.play_index(i);
            }
            View::Queue => {
                if let Some(i) = self.view.queue_list.selected() {
                    self.play_index(i);
                }
            }
            View::Lyrics => {}
        }
    }

    fn activate_result(&mut self, from: ResultsFrom) {
        let (results, list) = match from {
            ResultsFrom::Library => (&self.data.library.items, &self.view.library_list),
            ResultsFrom::Search => (&self.data.search.results, &self.view.search_list),
        };
        let Some(i) = list.selected() else {
            return;
        };
        let target = match results {
            Some(SearchResults::Songs(songs)) => {
                let songs = songs.clone();
                let mode = match from {
                    ResultsFrom::Library => QueueMode::Replace,
                    ResultsFrom::Search => QueueMode::AfterCurrent,
                };
                self.play_song(songs, i, mode);
                return;
            }
            Some(SearchResults::Albums(albums)) => albums
                .get(i)
                .map(|album| (Source::Album, album.id.clone(), album.title.clone())),
            Some(SearchResults::Artists(artists)) => artists
                .get(i)
                .map(|artist| (Source::Artist, artist.id.clone(), artist.name.clone())),
            Some(SearchResults::Playlists(playlists)) => playlists.get(i).map(|playlist| {
                (
                    Source::Playlist,
                    playlist.id.clone(),
                    playlist.title.clone(),
                )
            }),
            None => None,
        };
        if let Some((source, id, title)) = target {
            self.open(source, id, title);
        }
    }

    fn play_song(&mut self, songs: Vec<Track>, i: usize, mode: QueueMode) {
        let queue = &mut self.data.queue;
        let at = if mode == QueueMode::Replace {
            queue.tracks = songs;
            i
        } else {
            let Some(track) = songs.into_iter().nth(i) else {
                return;
            };
            let at = queue
                .current
                .map_or(queue.tracks.len(), |current| current + 1);
            queue.tracks.insert(at, track);
            at
        };
        queue.reset_history();
        self.play_index(at);
    }

    fn cycle_section(&mut self, direction: Direction) {
        let all = LibrarySection::ALL;
        let current = all
            .iter()
            .position(|section| *section == self.data.library.section)
            .unwrap_or(0);
        if let Some(section) = all.get(cycled(current, all.len(), direction)) {
            self.data.library.section = *section;
        }
        self.load_library();
    }

    fn on_account_key(&mut self, code: KeyCode) {
        let logged_in = self.data.auth == AuthStatus::LoggedIn;
        let Some(popup) = self.data.account.as_mut() else {
            return;
        };
        let rows = popup.sources.len() + usize::from(logged_in);
        match code {
            KeyCode::Esc | KeyCode::Char('q') => self.data.account = None,
            KeyCode::Char('j') | KeyCode::Down => {
                step(&mut self.view.account_list, rows, Direction::Forward);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                step(&mut self.view.account_list, rows, Direction::Backward);
            }
            KeyCode::Enter if !popup.busy => {
                if let Some(i) = self.view.account_list.selected() {
                    match popup.sources.get(i).map(|source| source.arg.clone()) {
                        Some(arg) => {
                            popup.busy = true;
                            self.login(arg);
                        }
                        None => self.logout(),
                    }
                }
            }
            KeyCode::Enter
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Delete
            | KeyCode::Insert
            | KeyCode::F(_)
            | KeyCode::Char(_)
            | KeyCode::Null
            | KeyCode::CapsLock
            | KeyCode::ScrollLock
            | KeyCode::NumLock
            | KeyCode::PrintScreen
            | KeyCode::Pause
            | KeyCode::Menu
            | KeyCode::KeypadBegin
            | KeyCode::Media(_)
            | KeyCode::Modifier(_)
            | KeyCode::Backspace => {}
        }
    }

    fn enqueue(&mut self, tracks: impl IntoIterator<Item = Track>) -> usize {
        let before = self.data.queue.tracks.len();
        self.data.queue.tracks.extend(tracks);
        self.data.queue.tracks.len() - before
    }

    fn add_selected(&mut self) {
        match self.selected_track() {
            Some(track) if self.data.view != View::Queue => {
                self.toast(ToastLevel::Info, format!("Queued {}", track.title));
                self.data.queue.tracks.push(track);
            }
            Some(_) => {}
            None => self.toast(ToastLevel::Info, "Open it and add its songs"),
        }
    }

    fn add_all(&mut self) {
        if self.data.view == View::Browse {
            let count = self.enqueue(self.data.browse.tracks.clone());
            self.toast(ToastLevel::Info, format!("Queued {count} tracks"));
        }
    }

    fn remove_selected(&mut self) {
        let Some(i) = self
            .view
            .queue_list
            .selected()
            .filter(|_| self.data.view == View::Queue)
        else {
            return;
        };
        let was_current = self.data.queue.remove(i);
        let len = self.data.queue.tracks.len();
        self.view
            .queue_list
            .select((len > 0).then(|| i.min(len - 1)));
        if was_current {
            if i < len {
                self.play_index(i);
            } else {
                self.stop();
            }
        }
    }

    fn move_selected(&mut self, direction: Direction) {
        if self.data.view != View::Queue {
            return;
        }
        if let Some(i) = self.view.queue_list.selected()
            && let Some(j) = self
                .data
                .queue
                .move_track(i, direction == Direction::Forward)
        {
            self.view.queue_list.select(Some(j));
        }
    }
}
