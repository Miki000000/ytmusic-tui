use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Margin, Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, BorderType, Cell, HighlightSpacing, ListState, Paragraph, Row, Scrollbar,
    ScrollbarOrientation, ScrollbarState, Table, TableState, Wrap,
};

use super::theme::{
    self, BASE, EQ, GREEN, MAUVE, OVERLAY, PEACH, SUBTEXT, SURFACE, TEXT, bold, dim, fg,
};
use super::{Border, Icon, empty_state, pane};
use crate::model::{
    Album, Artist, HomeSection, LibrarySection, Playlist, SearchKind, SearchResults, Track,
};
use crate::state::{AuthStatus, Data, More, View, ViewState};

const PROMPT_WIDTH: u16 = 3;
const ARTIST_COLUMN_MIN_WIDTH: u16 = 44;
const ALBUM_COLUMN_MIN_WIDTH: u16 = 76;

pub fn draw(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    match data.view {
        View::Search => search(frame, area, data, view),
        View::Browse => browse(frame, area, data, view),
        View::Queue => queue(frame, area, data, view),
        View::Lyrics => lyrics(frame, area, data, view),
        View::Library => library(frame, area, data, view),
        View::Home => home(frame, area, data, view),
    }
}

fn search(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let [input, tabs_area, results] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(area);
    search_box(frame, input, data);
    let kind = data.search.kind;
    let active = SearchKind::ALL.iter().position(|k| *k == kind).unwrap_or(0);
    tabs(
        frame,
        tabs_area,
        SearchKind::ALL.into_iter().map(SearchKind::label),
        active,
    );
    results_pane(frame, results, data, view);
}

fn search_box(frame: &mut Frame<'_>, area: Rect, data: &Data) {
    let search = &data.search;
    let border = if search.editing { MAUVE } else { OVERLAY };
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(border))
        .title(Line::styled(" Search ", bold(MAUVE)));
    if search.loading {
        block = block.title_top(
            Line::styled(
                format!(" {} searching ", theme::spinner(data.tick)),
                fg(PEACH),
            )
            .right_aligned(),
        );
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let avail = inner.width.saturating_sub(PROMPT_WIDTH);
    let before: String = search.input.chars().take(search.cursor).collect();
    let col = u16::try_from(Span::raw(before).width()).unwrap_or(u16::MAX);
    let scroll = col.saturating_sub(avail.saturating_sub(1));
    let body = if search.input.is_empty() && !search.editing {
        Span::styled("Search songs, albums, artists…  (press /)", dim())
    } else {
        Span::styled(search.input.as_str(), fg(TEXT))
    };
    let text_area = Rect::new(inner.x + PROMPT_WIDTH, inner.y, avail, inner.height);
    frame.render_widget(Paragraph::new(Line::from(" ❯ ").style(bold(border))), inner);
    frame.render_widget(Paragraph::new(body).scroll((0, scroll)), text_area);
    if search.editing {
        frame.set_cursor_position(Position::new(text_area.x + col - scroll, text_area.y));
    }
}

fn tabs(
    frame: &mut Frame<'_>,
    area: Rect,
    labels: impl Iterator<Item = &'static str>,
    active: usize,
) {
    let mut spans = vec![Span::raw(" ")];
    for (i, label) in labels.enumerate() {
        let text = format!(" {label} ");
        spans.push(if i == active {
            Span::styled(text, bold(BASE).bg(theme::color(MAUVE)))
        } else {
            Span::styled(text, fg(SUBTEXT))
        });
        spans.push(Span::raw(" "));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
    let hint = Line::styled("⇥ switch ", dim()).right_aligned();
    frame.render_widget(Paragraph::new(hint), area);
}

fn home(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let home = &data.home;
    let for_you_label = if home.for_you_label.is_empty() {
        HomeSection::ForYou.label()
    } else {
        home.for_you_label.as_str()
    };
    let (title, tracks) = match home.section {
        HomeSection::ListenAgain => ("↺ Listen again".to_owned(), &home.listen_again),
        HomeSection::ForYou => (format!("✦ {for_you_label}"), &home.for_you),
    };
    let active = HomeSection::ALL
        .iter()
        .position(|section| *section == home.section)
        .unwrap_or(0);
    let sub = if tracks.is_empty() {
        String::new()
    } else {
        format!("{} songs", tracks.len())
    };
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
    if tracks.is_empty() {
        let (text, icon) = home_message(data.auth, home.section, home.loading);
        empty_state(frame, inner, data.tick, text, icon);
        return;
    }
    let playing = data.queue.current_track().map(|track| track.id.as_str());
    let current = |_: usize, track: &Track| playing == Some(track.id.as_str());
    let marks = Marks {
        tick: data.tick,
        current: &current,
    };
    track_table(frame, inner, &mut view.home_list, tracks, &marks);
}

const fn home_message(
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
        (HomeSection::ListenAgain, AuthStatus::Expired) => (
            ("Your session expired", "Press L to sign in again"),
            Icon::Lock,
        ),
        (HomeSection::ListenAgain, AuthStatus::Checking) => {
            (("Checking your account…", ""), Icon::Spinner)
        }
        (HomeSection::ForYou, _) | (HomeSection::ListenAgain, AuthStatus::LoggedIn) => {
            if loading {
                (("Finding songs for you…", ""), Icon::Spinner)
            } else {
                (
                    ("Nothing here yet", "Press Tab to switch section"),
                    Icon::Notes,
                )
            }
        }
    }
}

fn results_pane(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let tick = data.tick;
    let playing = data.queue.current_track().map(|t| t.id.clone());
    let kind = data.search.kind;
    let count = data.search.results.as_ref().map_or(0, SearchResults::len);
    let sub = if count > 0 {
        let shown = count_label(count, data.search.more);
        format!("{shown} {}", kind.label().to_lowercase())
    } else {
        String::new()
    };
    let block = pane(kind.label(), &sub, !data.search.editing);
    let inner = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);
    let list = &mut view.search_list;
    match &data.search.results {
        None if data.search.loading => {
            empty_state(frame, inner, tick, ("Searching…", ""), Icon::Spinner);
        }
        None => empty_state(
            frame,
            inner,
            tick,
            (
                "Find your next favourite track",
                "Press / and type a song, album, artist or playlist",
            ),
            Icon::Notes,
        ),
        Some(found) if found.is_empty() => {
            let hint = format!("Nothing found for “{}”", data.search.query);
            empty_state(frame, inner, tick, ("No results", &hint), Icon::Notes);
        }
        Some(found) => {
            let env = TableEnv {
                playing: playing.as_deref(),
                tick,
                more: data.search.more,
            };
            results_table(frame, inner, list, found, &env);
        }
    }
}

struct TableEnv<'a> {
    playing: Option<&'a str>,
    tick: u64,
    more: More,
}

fn count_label(count: usize, more: More) -> String {
    match more {
        More::Exhausted => count.to_string(),
        More::Available | More::Loading => format!("{count}+"),
    }
}

fn results_table(
    frame: &mut Frame<'_>,
    area: Rect,
    list: &mut ListState,
    results: &SearchResults,
    env: &TableEnv<'_>,
) {
    let area = if env.more == More::Loading {
        let [table, footer] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        let label = format!("{} Loading more…", theme::spinner(env.tick));
        frame.render_widget(
            Paragraph::new(Line::styled(label, fg(PEACH))).centered(),
            footer,
        );
        table
    } else {
        area
    };
    match results {
        SearchResults::Songs(songs) => {
            let current = |_: usize, track: &Track| env.playing == Some(track.id.as_str());
            let marks = Marks {
                tick: env.tick,
                current: &current,
            };
            track_table(frame, area, list, songs, &marks);
        }
        SearchResults::Albums(albums_found) => albums(frame, area, list, albums_found),
        SearchResults::Artists(artists_found) => artists(frame, area, list, artists_found),
        SearchResults::Playlists(lists_found) => playlists(frame, area, list, lists_found),
    }
}

fn library(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let tick = data.tick;
    let auth = data.auth;
    let playing = data.queue.current_track().map(|t| t.id.clone());
    let active = LibrarySection::ALL
        .iter()
        .position(|s| *s == data.library.section)
        .unwrap_or(0);
    let count = data
        .library
        .items
        .as_ref()
        .filter(|_| auth == AuthStatus::LoggedIn)
        .map_or(0, SearchResults::len);
    let sub = if count > 0 {
        format!("{} items", count_label(count, data.library.more))
    } else {
        String::new()
    };
    let block = pane(data.library.section.label(), &sub, Border::Bright);
    let content = block.inner(area);
    frame.render_widget(block, area);
    let [tabs_area, inner] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(content);
    let inner = inner.inner(Margin::new(1, 0));
    tabs(
        frame,
        tabs_area,
        LibrarySection::ALL.into_iter().map(LibrarySection::label),
        active,
    );
    if let (AuthStatus::LoggedIn, Some(found)) = (auth, &data.library.items)
        && !found.is_empty()
    {
        let env = TableEnv {
            playing: playing.as_deref(),
            tick,
            more: data.library.more,
        };
        results_table(frame, inner, &mut view.library_list, found, &env);
    } else {
        let (text, icon) =
            library_message(auth, data.library.items.is_some(), data.library.loading);
        empty_state(frame, inner, tick, text, icon);
    }
}

const fn library_message(
    auth: AuthStatus,
    loaded: bool,
    loading: bool,
) -> ((&'static str, &'static str), Icon) {
    match auth {
        AuthStatus::LoggedOut => (
            (
                "Sign in to see your library",
                "Press L to import your browser's YouTube Music session",
            ),
            Icon::Lock,
        ),
        AuthStatus::Expired => (
            ("Your session expired", "Press L to sign in again"),
            Icon::Lock,
        ),
        AuthStatus::Checking => (("Checking your account…", ""), Icon::Spinner),
        AuthStatus::LoggedIn if loading => (("Loading your library…", ""), Icon::Spinner),
        AuthStatus::LoggedIn if loaded => (
            (
                "Nothing here yet",
                "Like or save something on YouTube Music",
            ),
            Icon::Notes,
        ),
        AuthStatus::LoggedIn => (
            ("Nothing loaded yet", "Press Tab to switch section"),
            Icon::Notes,
        ),
    }
}

fn albums(frame: &mut Frame<'_>, area: Rect, list: &mut ListState, items: &[Album]) {
    let cols = [
        ("", Constraint::Length(3)),
        ("Album", Constraint::Fill(3)),
        ("Artist", Constraint::Fill(2)),
        ("Year", Constraint::Length(6)),
    ];
    let vis = Visible::new(area, list, items.len());
    let rows = vis.slice(items).map(|(i, a)| {
        Row::new([
            index_cell(i),
            Cell::from(Span::styled(a.title.clone(), fg(TEXT))),
            Cell::from(Span::styled(a.artists.clone(), fg(SUBTEXT))),
            Cell::from(Span::styled(
                a.year.map(|y| y.to_string()).unwrap_or_default(),
                dim(),
            )),
        ])
    });
    draw_table(frame, area, &vis, &cols, rows.collect());
}

fn artists(frame: &mut Frame<'_>, area: Rect, list: &mut ListState, items: &[Artist]) {
    let cols = [
        ("", Constraint::Length(3)),
        ("Artist", Constraint::Fill(1)),
        ("Subscribers", Constraint::Length(16)),
    ];
    let vis = Visible::new(area, list, items.len());
    let rows = vis.slice(items).map(|(i, artist)| {
        let subs = artist
            .subscribers
            .map(|n| format!("{} subscribers", theme::fmt_count(n)))
            .unwrap_or_default();
        Row::new([
            index_cell(i),
            Cell::from(Span::styled(artist.name.clone(), fg(TEXT))),
            Cell::from(Span::styled(subs, dim())),
        ])
    });
    draw_table(frame, area, &vis, &cols, rows.collect());
}

fn playlists(frame: &mut Frame<'_>, area: Rect, list: &mut ListState, items: &[Playlist]) {
    let cols = [
        ("", Constraint::Length(3)),
        ("Playlist", Constraint::Fill(3)),
        ("By", Constraint::Fill(2)),
        ("Tracks", Constraint::Length(8)),
    ];
    let vis = Visible::new(area, list, items.len());
    let rows = vis.slice(items).map(|(i, p)| {
        Row::new([
            index_cell(i),
            Cell::from(Span::styled(p.title.clone(), fg(TEXT))),
            Cell::from(Span::styled(
                p.owner.clone().unwrap_or_default(),
                fg(SUBTEXT),
            )),
            Cell::from(Span::styled(
                p.track_count.map(|n| n.to_string()).unwrap_or_default(),
                dim(),
            )),
        ])
    });
    draw_table(frame, area, &vis, &cols, rows.collect());
}

fn index_cell(i: usize) -> Cell<'static> {
    Cell::from(Span::styled(format!("{:>2}", i + 1), dim()))
}

/// Rows that fit the area, because the selection must stay in view.
struct Visible {
    start: usize,
    rows: usize,
    len: usize,
    selected: Option<usize>,
}

impl Visible {
    fn new(area: Rect, list: &mut ListState, len: usize) -> Self {
        let rows = usize::from(area.height.saturating_sub(1));
        let sel = list.selected().map(|s| s.min(len.saturating_sub(1)));
        let mut start = list.offset().min(len.saturating_sub(rows));
        if let Some(row) = sel {
            if row < start {
                start = row;
            } else if rows > 0 && row >= start + rows {
                start = row + 1 - rows;
            }
        }
        *list.offset_mut() = start;
        Self {
            start,
            rows,
            len,
            selected: sel.map(|s| s - start),
        }
    }

    fn slice<'a, T>(&self, items: &'a [T]) -> impl Iterator<Item = (usize, &'a T)> {
        items.iter().enumerate().skip(self.start).take(self.rows)
    }
}

fn draw_table(
    frame: &mut Frame<'_>,
    area: Rect,
    vis: &Visible,
    cols: &[(&'static str, Constraint)],
    body: Vec<Row<'static>>,
) {
    let header = Row::new(cols.iter().map(|(h, _)| Cell::from(*h))).style(dim());
    let scrolling = vis.len > vis.rows && vis.rows > 0;
    let table_area = if scrolling {
        Rect::new(area.x, area.y, area.width - 1, area.height)
    } else {
        area
    };
    let widget = Table::new(body, cols.iter().map(|(_, w)| *w))
        .header(header)
        .column_spacing(2)
        .row_highlight_style(Style::new().bg(theme::color(SURFACE)).bold())
        .highlight_symbol(Line::styled("▌", fg(MAUVE)))
        .highlight_spacing(HighlightSpacing::Always);
    let mut table_state = TableState::default().with_selected(vis.selected);
    frame.render_stateful_widget(widget, table_area, &mut table_state);
    if scrolling {
        let mut bar = ScrollbarState::new(vis.len - vis.rows).position(vis.start);
        let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .thumb_symbol("┃")
            .track_symbol(Some("│"))
            .thumb_style(fg(MAUVE))
            .track_style(fg(SURFACE));
        let track = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
        frame.render_stateful_widget(scrollbar, track, &mut bar);
    }
}

struct Marks<'a> {
    tick: u64,
    current: &'a dyn Fn(usize, &Track) -> bool,
}

fn track_table(
    frame: &mut Frame<'_>,
    area: Rect,
    list: &mut ListState,
    tracks: &[Track],
    marks: &Marks<'_>,
) {
    let artist = area.width >= ARTIST_COLUMN_MIN_WIDTH;
    let album =
        area.width >= ALBUM_COLUMN_MIN_WIDTH && tracks.iter().any(|track| track.album.is_some());
    let has_time = tracks.iter().any(|track| track.duration.is_some());
    let mut cols = vec![("", Constraint::Length(3)), ("Title", Constraint::Fill(4))];
    if artist {
        cols.push(("Artist", Constraint::Fill(3)));
    }
    if album {
        cols.push(("Album", Constraint::Fill(3)));
    }
    if has_time {
        cols.push(("Time", Constraint::Length(6)));
    }
    let vis = Visible::new(area, list, tracks.len());
    let rows = vis.slice(tracks).map(|(i, track)| {
        let now = (marks.current)(i, track);
        let marker = if now {
            Cell::from(Span::styled(
                theme::cycle(&EQ, marks.tick, theme::EQ_TICKS_PER_FRAME),
                fg(GREEN),
            ))
        } else {
            index_cell(i)
        };
        let title = if now { bold(GREEN) } else { fg(TEXT) };
        let mut cells = vec![marker, Cell::from(Span::styled(track.title.clone(), title))];
        if artist {
            cells.push(Cell::from(Span::styled(track.artists.clone(), fg(SUBTEXT))));
        }
        if album {
            let name = track.album.clone().unwrap_or_default();
            cells.push(Cell::from(Span::styled(name, dim())));
        }
        if has_time {
            let time = track.duration.map(theme::fmt_time).unwrap_or_default();
            cells.push(Cell::from(Line::styled(time, dim()).right_aligned()));
        }
        Row::new(cells)
    });
    draw_table(frame, area, &vis, &cols, rows.collect());
}

fn browse(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let tick = data.tick;
    let playing = data.queue.current_track().map(|t| t.id.clone());
    let sub = if data.browse.tracks.is_empty() {
        String::new()
    } else {
        format!("{} tracks", data.browse.tracks.len())
    };
    let block = pane(&data.browse.title, &sub, Border::Bright);
    let inner = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);
    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(inner);
    frame.render_widget(
        Paragraph::new(Line::styled(data.browse.subtitle.as_str(), fg(SUBTEXT))),
        head,
    );
    if data.browse.loading {
        empty_state(frame, body, tick, ("Loading…", ""), Icon::Spinner);
    } else if data.browse.tracks.is_empty() {
        empty_state(
            frame,
            body,
            tick,
            ("Nothing here", "This list has no playable tracks"),
            Icon::Notes,
        );
    } else {
        let current = |_: usize, t: &Track| playing.as_deref() == Some(t.id.as_str());
        track_table(
            frame,
            body,
            &mut view.browse_list,
            &data.browse.tracks,
            &Marks {
                tick,
                current: &current,
            },
        );
    }
}

fn queue(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let tick = data.tick;
    let total: std::time::Duration = data.queue.tracks.iter().filter_map(|t| t.duration).sum();
    let sub = if data.queue.tracks.is_empty() {
        String::new()
    } else {
        format!(
            "{} tracks · {}",
            data.queue.tracks.len(),
            theme::fmt_time(total)
        )
    };
    let title = data
        .queue
        .mix
        .as_ref()
        .map_or_else(|| "Queue".to_owned(), |mix| format!("Mix · {}", mix.title));
    let block = pane(&title, &sub, Border::Bright);
    let inner = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);
    if data.queue.tracks.is_empty() {
        empty_state(
            frame,
            inner,
            tick,
            (
                "Your queue is empty",
                "Press a on a song to add it, or Enter to play right away",
            ),
            Icon::Notes,
        );
        return;
    }
    let current = data.queue.current;
    let is_current = |i: usize, _: &Track| current == Some(i);
    let marks = Marks {
        tick,
        current: &is_current,
    };
    track_table(
        frame,
        inner,
        &mut view.queue_list,
        &data.queue.tracks,
        &marks,
    );
}

fn lyrics(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let tick = data.tick;
    let title = data.queue.current_track().map_or("", |t| t.title.as_str());
    let block = pane("Lyrics", title, Border::Bright);
    let inner = block.inner(area).inner(Margin::new(2, 1));
    frame.render_widget(block, area);
    if data.lyrics.loading {
        empty_state(frame, inner, tick, ("Fetching lyrics…", ""), Icon::Spinner);
        return;
    }
    let Some(text) = data.lyrics.text.as_deref() else {
        let hint = if data.queue.current.is_some() {
            "No lyrics for this track"
        } else {
            "Play a song to see its lyrics"
        };
        empty_state(frame, inner, tick, (hint, ""), Icon::Notes);
        return;
    };
    let total = u16::try_from(text.lines().count()).unwrap_or(u16::MAX);
    view.lyrics_scroll = view.lyrics_scroll.min(total.saturating_sub(inner.height));
    let lines: Vec<Line<'_>> = text
        .lines()
        .skip(usize::from(view.lyrics_scroll))
        .take(usize::from(inner.height))
        .map(|line| {
            if line.starts_with('[') {
                Line::styled(line, fg(PEACH).italic())
            } else {
                Line::styled(line, fg(TEXT))
            }
        })
        .collect();
    let para = Paragraph::new(Text::from(lines))
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true });
    frame.render_widget(para, inner);
}
