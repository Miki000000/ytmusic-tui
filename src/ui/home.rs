use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};

use super::lists::{Marks, count_label, reserve_footer, tabs, track_table};
use super::theme::{self, MAUVE, SUBTEXT, SURFACE, TEXT, bold, dim, fg};
use super::{Border, Icon, empty_state, pane};
use crate::model::{HomeSection, Playlist, Track};
use crate::state::{AuthStatus, Data, Home, PlaylistsFocus, ViewState};

const LIST_PERCENT_WHEN_OPEN: u16 = 40;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Column {
    Wide,
    Focused,
    Dimmed,
}

pub fn draw(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let home = &data.home;
    let (title, sub) = heading(home);
    let active = HomeSection::ALL
        .iter()
        .position(|section| *section == home.section)
        .unwrap_or(0);
    let block = pane(&title, &sub, Border::Bright);
    let content = block.inner(area);
    frame.render_widget(block, area);
    let [tabs_area, inner] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(content);
    let inner = inner.inner(Margin::new(1, 0));
    tabs(
        frame,
        tabs_area,
        HomeSection::ALL.into_iter().map(HomeSection::label),
        active,
    );
    match home.section {
        HomeSection::Playlists => miller(frame, inner, data, view),
        HomeSection::ListenAgain | HomeSection::ForYou => song_section(frame, inner, data, view),
    }
}

fn heading(home: &Home) -> (String, String) {
    let (title, count, noun) = match home.section {
        HomeSection::ListenAgain => (
            "↺ Listen again".to_owned(),
            home.listen_again.len(),
            "songs",
        ),
        HomeSection::ForYou => {
            let label = if home.for_you_label.is_empty() {
                HomeSection::ForYou.label()
            } else {
                home.for_you_label.as_str()
            };
            (format!("✦ {label}"), home.for_you.len(), "songs")
        }
        HomeSection::Playlists => ("▤ Playlists".to_owned(), home.playlists.len(), "playlists"),
    };
    let sub = if count == 0 {
        String::new()
    } else {
        format!("{count} {noun}")
    };
    (title, sub)
}

fn song_section(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let home = &data.home;
    let tracks = home.tracks();
    if tracks.is_empty() {
        let (text, icon) = message(data.auth, home.section, home.loading);
        empty_state(frame, area, data.tick, text, icon);
        return;
    }
    let playing = data.queue.current_track().map(|track| track.id.as_str());
    let current = |_: usize, track: &Track| playing == Some(track.id.as_str());
    let marks = Marks {
        tick: data.tick,
        current: &current,
    };
    track_table(frame, area, &mut view.home_list, tracks, &marks);
}

fn miller(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let home = &data.home;
    if home.playlists.is_empty() {
        let (text, icon) = message(data.auth, home.section, home.loading);
        empty_state(frame, area, data.tick, text, icon);
        return;
    }
    let list = &mut view.home_playlists_list;
    if home.open.is_none() {
        playlist_list(frame, area, list, &home.playlists, Column::Wide);
        return;
    }
    let tracks_focused = home.focus == PlaylistsFocus::Tracks;
    let [left, divider, right] = Layout::horizontal([
        Constraint::Percentage(LIST_PERCENT_WHEN_OPEN),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(area);
    let left_heading = Line::styled("Playlists", heading_style(!tracks_focused));
    let left_body = column_body(frame, left, left_heading);
    let column = if tracks_focused {
        Column::Dimmed
    } else {
        Column::Focused
    };
    playlist_list(frame, left_body, list, &home.playlists, column);
    frame.render_widget(
        Block::new()
            .borders(Borders::LEFT)
            .border_style(fg(SURFACE)),
        divider,
    );
    open_tracks(frame, right, data, view, tracks_focused);
}

fn open_tracks(
    frame: &mut Frame<'_>,
    area: Rect,
    data: &Data,
    view: &mut ViewState,
    focused: bool,
) {
    let Some(open) = &data.home.open else {
        return;
    };
    let mut heading = vec![Span::styled(open.title.as_str(), heading_style(focused))];
    if !open.tracks.is_empty() {
        let count = count_label(open.tracks.len(), open.more);
        heading.push(Span::styled(format!("  {count} songs"), dim()));
    }
    let area = area.inner(Margin::new(1, 0));
    let body = column_body(frame, area, Line::from(heading));
    if open.tracks.is_empty() {
        let text = if open.loading {
            ("Loading playlist…", "")
        } else {
            ("Nothing here yet", "This playlist has no playable tracks")
        };
        let icon = if open.loading {
            Icon::Spinner
        } else {
            Icon::Notes
        };
        empty_state(frame, body, data.tick, text, icon);
        return;
    }
    let body = reserve_footer(frame, body, data.tick, open.more);
    let playing = data.queue.current_track().map(|track| track.id.as_str());
    let current = |_: usize, track: &Track| playing == Some(track.id.as_str());
    let marks = Marks {
        tick: data.tick,
        current: &current,
    };
    track_table(
        frame,
        body,
        &mut view.home_tracks_list,
        &open.tracks,
        &marks,
    );
}

const fn heading_style(focused: bool) -> Style {
    if focused { bold(MAUVE) } else { dim() }
}

fn column_body(frame: &mut Frame<'_>, area: Rect, heading: Line<'_>) -> Rect {
    let [head, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    frame.render_widget(Paragraph::new(heading), head);
    body
}

fn playlist_list(
    frame: &mut Frame<'_>,
    area: Rect,
    list: &mut ListState,
    items: &[Playlist],
    column: Column,
) {
    let rows: Vec<ListItem<'static>> = items
        .iter()
        .map(|playlist| {
            let mut spans = vec![Span::styled(playlist.title.clone(), fg(TEXT))];
            if column == Column::Wide {
                if let Some(owner) = &playlist.owner {
                    spans.push(Span::styled(format!("  {owner}"), fg(SUBTEXT)));
                }
                if let Some(count) = playlist.track_count {
                    spans.push(Span::styled(format!("  · {count} tracks"), dim()));
                }
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let highlight = if column == Column::Dimmed {
        bold(MAUVE)
    } else {
        Style::new().bg(theme::color(SURFACE)).bold()
    };
    let widget = List::new(rows)
        .highlight_style(highlight)
        .highlight_symbol(Line::styled("› ", fg(MAUVE)));
    frame.render_stateful_widget(widget, area, list);
}

const fn message(
    auth: AuthStatus,
    section: HomeSection,
    loading: bool,
) -> ((&'static str, &'static str), Icon) {
    match (section, auth) {
        (HomeSection::ListenAgain, AuthStatus::LoggedOut) => (
            (
                "Sign in to see what you listen to",
                "Press L to import your browser's YouTube Music session",
            ),
            Icon::Lock,
        ),
        (HomeSection::Playlists, AuthStatus::LoggedOut) => (
            (
                "Sign in to see your playlists",
                "Press L to import your browser's YouTube Music session",
            ),
            Icon::Lock,
        ),
        (HomeSection::ListenAgain | HomeSection::Playlists, AuthStatus::Expired) => (
            ("Your session expired", "Press L to sign in again"),
            Icon::Lock,
        ),
        (HomeSection::ListenAgain | HomeSection::Playlists, AuthStatus::Checking) => {
            (("Checking your account…", ""), Icon::Spinner)
        }
        (HomeSection::ForYou, _)
        | (HomeSection::ListenAgain | HomeSection::Playlists, AuthStatus::LoggedIn) => {
            if loading {
                (("Loading…", ""), Icon::Spinner)
            } else {
                (
                    ("Nothing here yet", "Press Tab to switch section"),
                    Icon::Notes,
                )
            }
        }
    }
}
