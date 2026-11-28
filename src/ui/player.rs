//! Now Playing card and the footer player bar.

use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Margin, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui_image::StatefulImage;

use super::pane;
use super::theme::{
    self, ACCENT, BASE, GREEN, MAUVE, OVERLAY, PEACH, PINK, SUBTEXT, SURFACE, TEXT, YELLOW, bold,
    dim, fg,
};
use crate::state::{PlayStatus, Repeat, State};

pub fn card(frame: &mut Frame<'_>, area: Rect, state: &mut State) {
    let block = pane("Now Playing", "", false);
    let inner = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);
    let [art, text] = Layout::vertical([Constraint::Min(0), Constraint::Length(6)]).areas(inner);
    let side = art.height.min(art.width / 2);
    if side >= 3 {
        let rect = Rect::new(
            art.x + (art.width - side * 2) / 2,
            art.y + (art.height - side) / 2,
            side * 2,
            side,
        );
        match state.cover.as_mut() {
            Some(cover) if state.queue.current.is_some() => {
                frame.render_stateful_widget(StatefulImage::default(), rect, cover);
            }
            _ => placeholder(frame, rect, state.tick),
        }
    }
    details(frame, text, state);
}

fn placeholder(frame: &mut Frame<'_>, area: Rect, tick: u64) {
    let span = usize::from(area.width) + usize::from(area.height) * 2;
    let shift = usize::try_from(tick * 6 % 2000).unwrap_or(0);
    let buf = frame.buffer_mut();
    for dy in 0..area.height {
        for dx in 0..area.width {
            let pos = usize::from(dx) + usize::from(dy) * 2;
            let u = (usize::from(theme::ratio(pos, span)) + shift) % 2000;
            let t = if u > 1000 { 2000 - u } else { u };
            let c = theme::gradient(&ACCENT, u16::try_from(t).unwrap_or(0));
            if let Some(cell) = buf.cell_mut((area.x + dx, area.y + dy)) {
                cell.set_bg(theme::color(theme::mix(c, BASE, 720)));
            }
        }
    }
    let (cx, cy) = (area.x + area.width / 2, area.y + area.height / 2);
    buf.set_string(cx.saturating_sub(1), cy, "♪", bold(TEXT));
}

fn details(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let w = usize::from(area.width);
    let lines = state.queue.current_track().map_or_else(
        || {
            vec![
                Line::styled("Nothing playing", bold(SUBTEXT)),
                Line::styled("Press / to search", dim()),
            ]
        },
        |t| {
            let mut lines: Vec<Line<'_>> = theme::wrap2(&t.title, w)
                .into_iter()
                .map(|l| Line::styled(l, bold(TEXT)))
                .collect();
            lines.push(Line::styled(theme::ellipsize(&t.artists, w), fg(MAUVE)));
            let album = t.album.as_deref().unwrap_or_default();
            lines.push(Line::styled(theme::ellipsize(album, w), dim()));
            lines.push(status_line(state));
            lines
        },
    );
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
}

fn status_line(state: &State) -> Line<'static> {
    match state.playback.status {
        PlayStatus::Playing => Line::styled(
            format!("{} playing", theme::cycle(&theme::EQ, state.tick, 3)),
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
    let p = &state.playback;
    let icon = match p.status {
        PlayStatus::Playing => "▶",
        PlayStatus::Paused => "⏸",
        PlayStatus::Loading => theme::spinner(state.tick),
        PlayStatus::Stopped => "■",
    };
    let left = format!(" {icon}  {} ", theme::fmt_time(p.position));
    let right = format!(" {} ", theme::fmt_time(p.duration));
    let lw = u16::try_from(left.chars().count()).unwrap_or(0);
    let rw = u16::try_from(right.chars().count()).unwrap_or(0);
    let width = area.width.saturating_sub(lw + rw);
    let buf = frame.buffer_mut();
    buf.set_string(area.x, area.y, &left, bold(TEXT));
    buf.set_string(area.x + lw + width, area.y, &right, fg(SUBTEXT));

    let len = usize::from(width);
    let filled = if p.duration.is_zero() {
        0
    } else {
        len * usize::from(permille(p.position, p.duration)) / 1000
    };
    let sweep = usize::try_from(state.tick * 2).unwrap_or(0) % (len + 8);
    for i in 0..len {
        let x = area.x + lw + u16::try_from(i).unwrap_or(0);
        let (sym, style) = if p.status == PlayStatus::Loading {
            let hot = i + 8 > sweep && i < sweep;
            ("━", fg(if hot { PEACH } else { SURFACE }))
        } else if i < filled {
            ("━", fg(theme::gradient(&ACCENT, theme::ratio(i, len))))
        } else if i == filled && !p.duration.is_zero() {
            ("●", bold(PINK))
        } else {
            ("─", fg(SURFACE))
        };
        buf.set_string(x, area.y, sym, style);
    }
}

fn permille(pos: Duration, total: Duration) -> u16 {
    let v = pos.as_millis() * 1000 / total.as_millis().max(1);
    u16::try_from(v.min(1000)).unwrap_or(1000)
}

fn toggle(label: &'static str, on: bool, color: theme::Rgb) -> Span<'static> {
    Span::styled(label, if on { bold(color) } else { fg(OVERLAY) })
}

fn controls(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let q = &state.queue;
    let repeat = match q.repeat {
        Repeat::Off => "↻ repeat",
        Repeat::All => "↻ all",
        Repeat::One => "↻ one",
    };
    let toggles = Line::from(vec![
        toggle("⇄ shuffle", q.shuffle, MAUVE),
        Span::raw("  "),
        toggle(repeat, q.repeat != Repeat::Off, PINK),
        Span::raw("  "),
        toggle("∞ autoplay", q.autoplay, PEACH),
        Span::raw("   "),
    ]);
    let vol = state.playback.volume;
    let cells = 10;
    let on = usize::from(vol.min(100)).div_ceil(10);
    let mut volume = vec![Span::styled("♪ ", fg(SUBTEXT))];
    for i in 0..cells {
        volume.push(if i < on {
            Span::styled("▰", fg(theme::gradient(&ACCENT, theme::ratio(i, cells))))
        } else {
            Span::styled("▱", fg(SURFACE))
        });
    }
    volume.push(Span::styled(format!(" {vol:>3}% "), fg(SUBTEXT)));
    let volume = Line::from(volume);
    let tw = u16::try_from(toggles.width()).unwrap_or(0);
    let vw = u16::try_from(volume.width()).unwrap_or(0);
    let [title, toggles_area, volume_area] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(tw),
        Constraint::Length(vw),
    ])
    .areas(area);
    if area.width >= 90
        && let Some(t) = q.current_track()
    {
        let full = format!("{} · {}", t.title, t.artists);
        let shown = theme::ellipsize(&full, usize::from(title.width.saturating_sub(3)));
        let split = t.title.chars().count();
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
