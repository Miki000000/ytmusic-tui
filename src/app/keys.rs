use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::widgets::ListState;

use super::{App, Source};
use crate::model::{SearchKind, SearchResults, Track};
use crate::state::{AccountPopup, AuthStatus, LibrarySection, Repeat, ToastLevel, View};

const SEEK_SECS: i32 = 5;
const VOLUME_STEP: u8 = 5;

fn step(list: &mut ListState, len: usize, down: bool) {
    if len == 0 {
        return;
    }
    let next = match (list.selected(), down) {
        (None, _) => 0,
        (Some(i), true) => (i + 1).min(len - 1),
        (Some(i), false) => i.saturating_sub(1),
    };
    list.select(Some(next));
}

fn byte_index(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map_or(s.len(), |(i, _)| i)
}

fn remove_char(s: &mut String, chars: usize) {
    s.replace_range(byte_index(s, chars)..byte_index(s, chars + 1), "");
}

impl App {
    pub(super) fn on_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
        } else if self.state.search.editing {
            self.on_search_key(key.code);
        } else if self.state.account.is_some() {
            self.on_account_key(key.code);
        } else if self.state.show_help {
            self.state.show_help = false;
        } else {
            self.on_command(key.code);
        }
    }

    fn on_search_key(&mut self, code: KeyCode) {
        let s = &mut self.state.search;
        let len = s.input.chars().count();
        match code {
            KeyCode::Esc => s.editing = false,
            KeyCode::Enter => self.search(),
            KeyCode::Tab => self.cycle_kind(true),
            KeyCode::BackTab => self.cycle_kind(false),
            KeyCode::Char(c) => {
                s.input.insert(byte_index(&s.input, s.cursor), c);
                s.cursor += 1;
            }
            KeyCode::Backspace if s.cursor > 0 => {
                remove_char(&mut s.input, s.cursor - 1);
                s.cursor -= 1;
            }
            KeyCode::Delete if s.cursor < len => {
                remove_char(&mut s.input, s.cursor);
            }
            KeyCode::Left => s.cursor = s.cursor.saturating_sub(1),
            KeyCode::Right => s.cursor = (s.cursor + 1).min(len),
            KeyCode::Home => s.cursor = 0,
            KeyCode::End => s.cursor = len,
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

    fn cycle_kind(&mut self, forward: bool) {
        let all = SearchKind::ALL;
        let i = all
            .iter()
            .position(|k| *k == self.state.search.kind)
            .unwrap_or(0);
        let i = if forward {
            (i + 1) % all.len()
        } else {
            (i + all.len() - 1) % all.len()
        };
        if let Some(kind) = all.get(i) {
            self.state.search.kind = *kind;
        }
        if !self.state.search.query.is_empty() {
            self.state.search.input.clone_from(&self.state.search.query);
            self.search();
        }
    }

    fn on_command(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.state.show_help = true,
            KeyCode::Char('/') => {
                self.state.view = View::Search;
                self.state.search.editing = true;
                self.state.search.cursor = self.state.search.input.chars().count();
            }
            KeyCode::Tab if self.state.view == View::Library => self.cycle_section(true),
            KeyCode::BackTab if self.state.view == View::Library => self.cycle_section(false),
            KeyCode::Tab => self.cycle_kind(true),
            KeyCode::BackTab => self.cycle_kind(false),
            KeyCode::Char('4') => {
                self.state.view = View::Library;
                if self.state.library.items.is_none() && !self.state.library.loading {
                    self.load_library();
                }
            }
            KeyCode::Char('L') => self.open_account(),
            KeyCode::Char('2') => self.state.view = View::Queue,
            KeyCode::Char('3') => self.state.view = View::Lyrics,
            KeyCode::Char('j') | KeyCode::Down => self.move_selection(true),
            KeyCode::Char('k') | KeyCode::Up => self.move_selection(false),
            KeyCode::Char('g') => self.jump(false),
            KeyCode::Char('G') => self.jump(true),
            KeyCode::Enter => self.activate(),
            KeyCode::Char('a') => self.add_selected(),
            KeyCode::Char('A') => self.add_all(),
            KeyCode::Esc | KeyCode::Backspace if self.state.view == View::Browse => {
                self.state.view = self.origin;
            }
            KeyCode::Esc | KeyCode::Backspace
                if self.state.view == View::Search && self.state.search.results.is_some() =>
            {
                self.state.search.results = None;
            }
            KeyCode::Char('1') | KeyCode::Esc | KeyCode::Backspace => {
                self.state.view = View::Search;
            }
            KeyCode::Char(' ') => self.toggle_pause(),
            KeyCode::Char('n') => self.advance(false),
            KeyCode::Char('p') => self.previous(),
            KeyCode::Left => self.seek(-SEEK_SECS),
            KeyCode::Right => self.seek(SEEK_SECS),
            KeyCode::Char('+' | '=') => self.volume(true),
            KeyCode::Char('-') => self.volume(false),
            KeyCode::Char('s') => {
                let q = &mut self.state.queue;
                q.shuffle = !q.shuffle;
                q.reset_history();
            }
            KeyCode::Char('r') => self.cycle_repeat(),
            KeyCode::Char('R') => self.radio_from_selection(),
            KeyCode::Char('o') => self.state.queue.autoplay = !self.state.queue.autoplay,
            KeyCode::Char('d') => self.remove_selected(),
            KeyCode::Char('J') => self.move_selected(true),
            KeyCode::Char('K') => self.move_selected(false),
            KeyCode::Home
            | KeyCode::End
            | KeyCode::PageUp
            | KeyCode::PageDown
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
            | KeyCode::Modifier(_) => {}
        }
    }

    fn open_account(&mut self) {
        self.state.account = Some(AccountPopup {
            list: ListState::default().with_selected(Some(0)),
            busy: false,
            sources: crate::browsers::detect(),
        });
    }

    const fn cycle_repeat(&mut self) {
        let q = &mut self.state.queue;
        q.repeat = match q.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
    }

    fn radio_from_selection(&mut self) {
        if let Some(seed) = self
            .selected_track()
            .or_else(|| self.state.queue.current_track().cloned())
        {
            self.start_radio(seed, true);
        }
    }

    fn seek(&self, secs: i32) {
        if let Some(p) = &self.player {
            p.seek(secs);
        }
    }

    fn volume(&mut self, up: bool) {
        let v = &mut self.state.playback.volume;
        *v = if up {
            (*v + VOLUME_STEP).min(100)
        } else {
            v.saturating_sub(VOLUME_STEP)
        };
        if let Some(p) = &self.player {
            p.set_volume(*v);
        }
    }

    fn move_selection(&mut self, down: bool) {
        let s = &mut self.state;
        match s.view {
            View::Search if s.search.results.is_none() => {
                step(&mut s.recommended.list, s.recommended.tracks.len(), down);
            }
            View::Search => step(
                &mut s.search.list,
                s.search.results.as_ref().map_or(0, SearchResults::len),
                down,
            ),
            View::Library => step(
                &mut s.library.list,
                s.library.items.as_ref().map_or(0, SearchResults::len),
                down,
            ),
            View::Browse => step(&mut s.browse.list, s.browse.tracks.len(), down),
            View::Queue => step(&mut s.queue.list, s.queue.tracks.len(), down),
            View::Lyrics => {
                s.lyrics.scroll = if down {
                    s.lyrics.scroll.saturating_add(1)
                } else {
                    s.lyrics.scroll.saturating_sub(1)
                };
            }
        }
    }

    fn jump(&mut self, bottom: bool) {
        let s = &mut self.state;
        let (list, len) = match s.view {
            View::Search if s.search.results.is_none() => {
                (&mut s.recommended.list, s.recommended.tracks.len())
            }
            View::Search => (
                &mut s.search.list,
                s.search.results.as_ref().map_or(0, SearchResults::len),
            ),
            View::Library => (
                &mut s.library.list,
                s.library.items.as_ref().map_or(0, SearchResults::len),
            ),
            View::Browse => (&mut s.browse.list, s.browse.tracks.len()),
            View::Queue => (&mut s.queue.list, s.queue.tracks.len()),
            View::Lyrics => {
                s.lyrics.scroll = if bottom { u16::MAX } else { 0 };
                return;
            }
        };
        list.select((len > 0).then(|| if bottom { len - 1 } else { 0 }));
    }

    pub(super) fn selected_track(&self) -> Option<Track> {
        let s = &self.state;
        match s.view {
            View::Search if s.search.results.is_none() => s
                .recommended
                .tracks
                .get(s.recommended.list.selected()?)
                .cloned(),
            View::Search => match (&s.search.results, s.search.list.selected()) {
                (Some(SearchResults::Songs(v)), Some(i)) => v.get(i).cloned(),
                _ => None,
            },
            View::Library => match (&s.library.items, s.library.list.selected()) {
                (Some(SearchResults::Songs(v)), Some(i)) => v.get(i).cloned(),
                _ => None,
            },
            View::Browse => s.browse.tracks.get(s.browse.list.selected()?).cloned(),
            View::Queue => s.queue.tracks.get(s.queue.list.selected()?).cloned(),
            View::Lyrics => None,
        }
    }

    fn activate(&mut self) {
        match self.state.view {
            View::Search if self.state.search.results.is_none() => {
                let Some(i) = self.state.recommended.list.selected() else {
                    return;
                };
                let songs = self.state.recommended.tracks.clone();
                self.play_song(songs, i, true);
            }
            View::Search => self.activate_result(false),
            View::Library => self.activate_result(true),
            View::Browse => {
                let Some(i) = self.state.browse.list.selected() else {
                    return;
                };
                self.state
                    .queue
                    .tracks
                    .clone_from(&self.state.browse.tracks);
                self.state.queue.reset_history();
                self.play_index(i);
            }
            View::Queue => {
                if let Some(i) = self.state.queue.list.selected() {
                    self.play_index(i);
                }
            }
            View::Lyrics => {}
        }
    }

    fn activate_result(&mut self, library: bool) {
        let (results, list) = if library {
            (&self.state.library.items, &self.state.library.list)
        } else {
            (&self.state.search.results, &self.state.search.list)
        };
        let Some(i) = list.selected() else {
            return;
        };
        let target = match results {
            Some(SearchResults::Songs(v)) => {
                let songs = v.clone();
                self.play_song(songs, i, library);
                return;
            }
            Some(SearchResults::Albums(v)) => v
                .get(i)
                .map(|a| (Source::Album, a.id.clone(), a.title.clone())),
            Some(SearchResults::Artists(v)) => v
                .get(i)
                .map(|a| (Source::Artist, a.id.clone(), a.name.clone())),
            Some(SearchResults::Playlists(v)) => v
                .get(i)
                .map(|p| (Source::Playlist, p.id.clone(), p.title.clone())),
            None => None,
        };
        if let Some((source, id, title)) = target {
            self.open(source, id, title);
        }
    }

    fn play_song(&mut self, songs: Vec<Track>, i: usize, replace_queue: bool) {
        let q = &mut self.state.queue;
        let at = if replace_queue {
            q.tracks = songs;
            i
        } else {
            let Some(track) = songs.into_iter().nth(i) else {
                return;
            };
            let at = q.current.map_or(q.tracks.len(), |c| c + 1);
            q.tracks.insert(at, track);
            at
        };
        q.reset_history();
        self.play_index(at);
    }

    fn cycle_section(&mut self, forward: bool) {
        let all = LibrarySection::ALL;
        let i = all
            .iter()
            .position(|s| *s == self.state.library.section)
            .unwrap_or(0);
        let i = if forward {
            (i + 1) % all.len()
        } else {
            (i + all.len() - 1) % all.len()
        };
        if let Some(section) = all.get(i) {
            self.state.library.section = *section;
        }
        self.load_library();
    }

    fn on_account_key(&mut self, code: KeyCode) {
        let logged_in = self.state.auth == AuthStatus::LoggedIn;
        let Some(popup) = self.state.account.as_mut() else {
            return;
        };
        let rows = popup.sources.len() + usize::from(logged_in);
        match code {
            KeyCode::Esc | KeyCode::Char('q') => self.state.account = None,
            KeyCode::Char('j') | KeyCode::Down => step(&mut popup.list, rows, true),
            KeyCode::Char('k') | KeyCode::Up => step(&mut popup.list, rows, false),
            KeyCode::Enter if !popup.busy => {
                if let Some(i) = popup.list.selected() {
                    match popup.sources.get(i).map(|s| s.arg.clone()) {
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
        let before = self.state.queue.tracks.len();
        self.state.queue.tracks.extend(tracks);
        self.state.queue.tracks.len() - before
    }

    fn add_selected(&mut self) {
        match self.selected_track() {
            Some(t) if self.state.view != View::Queue => {
                self.toast(ToastLevel::Info, format!("Queued {}", t.title));
                self.state.queue.tracks.push(t);
            }
            Some(_) => {}
            None => self.toast(ToastLevel::Info, "Open it and add its songs"),
        }
    }

    fn add_all(&mut self) {
        if self.state.view == View::Browse {
            let n = self.enqueue(self.state.browse.tracks.clone());
            self.toast(ToastLevel::Info, format!("Queued {n} tracks"));
        }
    }

    fn remove_selected(&mut self) {
        let Some(i) = self
            .state
            .queue
            .list
            .selected()
            .filter(|_| self.state.view == View::Queue)
        else {
            return;
        };
        let was_current = self.state.queue.remove(i);
        let len = self.state.queue.tracks.len();
        self.state
            .queue
            .list
            .select((len > 0).then(|| i.min(len - 1)));
        if was_current {
            if i < len {
                self.play_index(i);
            } else {
                self.stop();
            }
        }
    }

    fn move_selected(&mut self, down: bool) {
        if self.state.view != View::Queue {
            return;
        }
        if let Some(i) = self.state.queue.list.selected()
            && let Some(j) = self.state.queue.move_track(i, down)
        {
            self.state.queue.list.select(Some(j));
        }
    }
}
