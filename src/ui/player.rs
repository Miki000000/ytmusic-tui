use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Margin, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui_image::StatefulImage;
use ratatui_image::protocol::StatefulProtocol;

use super::theme::{
    self, ACCENT, BASE, GREEN, MAUVE, OVERLAY, PEACH, PINK, SUBTEXT, SURFACE, TEXT, YELLOW, bold,
    dim, fg,
};
use super::{Border, pane};
use crate::state::{PlayStatus, Repeat, State};

const SELECTED_MIN_HEIGHT: u16 = 19;
const SELECTED_MIN_WIDTH: u16 = 24;
const SELECTED_HEIGHT: u16 = 5;
const MIN_ART_SIDE: u16 = 3;
const PLACEHOLDER_SPEED: usize = 6;
const PLACEHOLDER_PERIOD: usize = 2000;
const PLACEHOLDER_TINT_PERMILLE: u16 = 720;
const LOADING_SWEEP_WIDTH: usize = 8;
const VOLUME_CELLS: usize = 10;
const VOLUME_MAX: u8 = 100;
const TITLE_MIN_WIDTH: u16 = 90;
const TITLE_PADDING: u16 = 3;

pub fn card(frame: &mut Frame<'_>, area: Rect, state: &mut State) {
    let playing = state.queue.current.is_some();
    let previewing = state.preview.is_some();
    let title = if playing || !previewing {
        "Now Playing"
    } else {
        "Preview"
    };
    let block = pane(title, "", Border::Muted);
    let inner = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);
    let show_selected = playing
        && previewing
        && inner.height >= SELECTED_MIN_HEIGHT
        && inner.width >= SELECTED_MIN_WIDTH;
    let [art, text, selected] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(6),
        Constraint::Length(if show_selected { SELECTED_HEIGHT } else { 0 }),
    ])
    .areas(inner);
    let side = art.height.min(art.width / 2);
    if side >= MIN_ART_SIDE {
        let rect = Rect::new(
            art.x + (art.width - side * 2) / 2,
            art.y + (art.height - side) / 2,
            side * 2,
            side,
        );
        let tick = state.tick;
        if playing {
            cover_or_placeholder(frame, rect, state.cover.as_mut(), tick);
        } else {
            let cover = state
                .preview
                .as_mut()
                .map(|p| &mut p.cover)
                .and_then(Option::as_mut);
            cover_or_placeholder(frame, rect, cover, tick);
        }
    }
    details(frame, text, state);
    if show_selected {
        selected_block(frame, selected, state);
    }
}

fn cover_or_placeholder(
    frame: &mut Frame<'_>,
    rect: Rect,
    cover: Option<&mut StatefulProtocol>,
    tick: u64,
) {
    match cover {
        Some(cover) => frame.render_stateful_widget(StatefulImage::default(), rect, cover),
        None => placeholder(frame, rect, tick),
    }
}

fn selected_block(frame: &mut Frame<'_>, area: Rect, state: &mut State) {
    let [head, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    frame.render_widget(Paragraph::new(Line::styled("Selected", dim())), head);
    let [cover, _, text] = Layout::horizontal([
        Constraint::Length(8),
        Constraint::Length(2),
        Constraint::Min(0),
    ])
    .areas(body);
    let tick = state.tick;
    let image = state
        .preview
        .as_mut()
        .map(|p| &mut p.cover)
        .and_then(Option::as_mut);
    cover_or_placeholder(frame, cover, image, tick);
    let width = usize::from(text.width);
    let lines = state
        .preview
        .as_ref()
        .map_or_else(Vec::new, |p| title_lines(&p.title, &p.subtitle, width));

    let [_, middle, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(u16::try_from(lines.len()).unwrap_or(u16::MAX)),
        Constraint::Fill(1),
    ])
    .areas(text);
    frame.render_widget(Paragraph::new(lines), middle);
}

fn placeholder(frame: &mut Frame<'_>, area: Rect, tick: u64) {
    let span = usize::from(area.width) + usize::from(area.height) * 2;
    let shift = usize::try_from(tick).unwrap_or(0) * PLACEHOLDER_SPEED % PLACEHOLDER_PERIOD;
    let buf = frame.buffer_mut();
    for dy in 0..area.height {
        for dx in 0..area.width {
            let pos = usize::from(dx) + usize::from(dy) * 2;
            let offset = (usize::from(theme::ratio(pos, span)) + shift) % PLACEHOLDER_PERIOD;
            let folded = if offset > PLACEHOLDER_PERIOD / 2 {
                PLACEHOLDER_PERIOD - offset
            } else {
                offset
            };
            let tint = theme::gradient(&ACCENT, u16::try_from(folded).unwrap_or(0));
            if let Some(cell) = buf.cell_mut((area.x + dx, area.y + dy)) {
                cell.bg = theme::color(theme::mix(tint, BASE, PLACEHOLDER_TINT_PERMILLE));
            }
        }
    }
    let (cx, cy) = (area.x + area.width / 2, area.y + area.height / 2);
    buf.set_string(cx.saturating_sub(1), cy, "♪", bold(TEXT));
}

fn title_lines<'a>(title: &str, sub: &str, width: usize) -> Vec<Line<'a>> {
    let mut lines: Vec<Line<'_>> = theme::wrap2(title, width)
        .into_iter()
        .map(|l| Line::styled(l, bold(TEXT)))
        .collect();
    lines.push(Line::styled(theme::ellipsize(sub, width), fg(MAUVE)));
    lines
}

fn details(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let width = usize::from(area.width);
    let idle = || {
        state.preview.as_ref().map_or_else(
            || {
                vec![
                    Line::styled("Nothing playing", bold(SUBTEXT)),
                    Line::styled("Press / to search", dim()),
                ]
            },
            |p| title_lines(&p.title, &p.subtitle, width),
        )
    };
    let lines = state.queue.current_track().map_or_else(idle, |track| {
        let mut lines = title_lines(&track.title, &track.artists, width);
        let album = track.album.as_deref().unwrap_or_default();
        lines.push(Line::styled(theme::ellipsize(album, width), dim()));
        lines.push(status_line(state));
        lines
    });
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
}

fn status_line(state: &State) -> Line<'static> {
    match state.playback.status {
        PlayStatus::Playing => Line::styled(
            format!(
                "{} playing",
                theme::cycle(&theme::EQ, state.tick, theme::EQ_TICKS_PER_FRAME)
            ),
            fg(GREEN),
        ),
        PlayStatus::Paused => Line::styled("⏸ paused", fg(YELLOW)),
        PlayStatus::Loading => Line::styled(
            format!("{} buffering", theme::spinner(state.tick)),
            fg(PEACH),
        ),
        PlayStatus::Stopped => Line::styled("■ stopped", dim()),
    }
}

pub fn bar(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let [top, bottom] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
    progress(frame, top, state);
    controls(frame, bottom, state);
}

fn progress(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let play = &state.playback;
    let icon = match play.status {
        PlayStatus::Playing => "▶",
        PlayStatus::Paused => "⏸",
        PlayStatus::Loading => theme::spinner(state.tick),
        PlayStatus::Stopped => "■",
    };
    let left = format!(" {icon}  {} ", theme::fmt_time(play.position));
    let right = format!(" {} ", theme::fmt_time(play.duration));
    let lw = u16::try_from(left.chars().count()).unwrap_or(0);
    let rw = u16::try_from(right.chars().count()).unwrap_or(0);
    let width = area.width.saturating_sub(lw + rw);
    let buf = frame.buffer_mut();
    buf.set_string(area.x, area.y, &left, bold(TEXT));
    buf.set_string(area.x + lw + width, area.y, &right, fg(SUBTEXT));

    let len = usize::from(width);
    let filled = if play.duration.is_zero() {
        0
    } else {
        len * usize::from(permille(play.position, play.duration)) / usize::from(theme::PERMILLE)
    };
    let sweep = usize::try_from(state.tick * 2).unwrap_or(0) % (len + LOADING_SWEEP_WIDTH);
    for i in 0..len {
        let x = area.x + lw + u16::try_from(i).unwrap_or(0);
        let (sym, style) = if play.status == PlayStatus::Loading {
            let hot = i + LOADING_SWEEP_WIDTH > sweep && i < sweep;
            ("━", fg(if hot { PEACH } else { SURFACE }))
        } else if i < filled {
            ("━", fg(theme::gradient(&ACCENT, theme::ratio(i, len))))
        } else if i == filled && !play.duration.is_zero() {
            ("●", bold(PINK))
        } else {
            ("─", fg(SURFACE))
        };
        buf.set_string(x, area.y, sym, style);
    }
}

fn permille(pos: Duration, total: Duration) -> u16 {
    let full = u128::from(theme::PERMILLE);
    let millis = pos.as_millis() * full / total.as_millis().max(1);
    u16::try_from(millis.min(full)).unwrap_or(theme::PERMILLE)
}

fn toggle(label: &'static str, on: bool, color: theme::Rgb) -> Span<'static> {
    Span::styled(label, if on { bold(color) } else { fg(OVERLAY) })
}

fn volume_line(volume: u8) -> Line<'static> {
    let cells = VOLUME_CELLS;
    let on = usize::from(volume.min(VOLUME_MAX)).div_ceil(usize::from(VOLUME_MAX) / cells);
    let mut spans = vec![Span::styled("♪ ", fg(SUBTEXT))];
    for i in 0..cells {
        spans.push(if i < on {
            Span::styled("▰", fg(theme::gradient(&ACCENT, theme::ratio(i, cells))))
        } else {
            Span::styled("▱", fg(SURFACE))
        });
    }
    spans.push(Span::styled(format!(" {volume:>3}% "), fg(SUBTEXT)));
    Line::from(spans)
}

fn controls(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let queue = &state.queue;
    let repeat = match queue.repeat {
        Repeat::Off => "↻ repeat",
        Repeat::All => "↻ all",
        Repeat::One => "↻ one",
    };
    let toggles = Line::from(vec![
        toggle("⇄ shuffle", queue.shuffle, MAUVE),
        Span::raw("  "),
        toggle(repeat, queue.repeat != Repeat::Off, PINK),
        Span::raw("  "),
        toggle("∞ autoplay", queue.autoplay, PEACH),
        Span::raw("   "),
    ]);
    let volume = volume_line(state.playback.volume);
    let toggles_width = u16::try_from(toggles.width()).unwrap_or(0);
    let volume_width = u16::try_from(volume.width()).unwrap_or(0);
    let [title, toggles_area, volume_area] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(toggles_width),
        Constraint::Length(volume_width),
    ])
    .areas(area);
    if area.width >= TITLE_MIN_WIDTH
        && let Some(track) = queue.current_track()
    {
        let full = format!("{} · {}", track.title, track.artists);
        let shown = theme::ellipsize(
            &full,
            usize::from(title.width.saturating_sub(TITLE_PADDING)),
        );
        let split = track.title.chars().count();
        let head: String = shown.chars().take(split).collect();
        let tail: String = shown.chars().skip(split).collect();
        let line = Line::from(vec![
            Span::raw(" "),
            Span::styled(head, fg(TEXT)),
            Span::styled(tail, fg(SUBTEXT)),
        ]);
        frame.render_widget(Paragraph::new(line), title);
    }
    frame.render_widget(Paragraph::new(toggles), toggles_area);
    frame.render_widget(Paragraph::new(volume), volume_area);
}
