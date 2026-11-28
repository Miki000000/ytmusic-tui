//! Rendering.

mod account;
mod lists;
mod player;
mod theme;
mod viz;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use self::theme::{
    ACCENT, BASE, GREEN, MAUVE, OVERLAY, PEACH, PINK, RED, SKY, SUBTEXT, SURFACE, TEXT, YELLOW,
    bold, dim, fg,
};
use crate::state::{AuthStatus, PlayStatus, State, ToastLevel, View};

const MIN_WIDTH: u16 = 40;
const MIN_HEIGHT: u16 = 10;
const CARD_WIDTH: u16 = 34;

pub fn draw(frame: &mut Frame<'_>, state: &mut State) {
    let area = frame.area();
    frame.render_widget(
        Block::new().style(ratatui::style::Style::new().bg(theme::color(BASE))),
        area,
    );
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        let msg = Paragraph::new("terminal too small")
            .style(dim())
            .alignment(Alignment::Center);
        frame.render_widget(
            msg,
            area.centered(Constraint::Fill(1), Constraint::Length(1)),
        );
        return;
    }
    let viz_h = match area.height {
        34.. => 9,
        26..34 => 6,
        20..26 => 4,
        _ => 0,
    };
    let [header, main, viz, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(5),
        Constraint::Length(viz_h),
        Constraint::Length(2),
    ])
    .areas(area.inner(Margin::new(1, 0)));

    header_bar(frame, header, state);
    if main.width >= 90 {
        let [list, card] =
            Layout::horizontal([Constraint::Min(0), Constraint::Length(CARD_WIDTH)]).areas(main);
        lists::draw(frame, list, state);
        player::card(frame, card, state);
    } else {
        lists::draw(frame, main, state);
    }
    viz::draw(frame, viz, state);
    player::bar(frame, footer, state);
    toast(frame, area, state);
    if state.show_help {
        help(frame, area);
    }
    account::draw(frame, area, state);
}

fn header_bar(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let mut spans = vec![Span::raw(" ♫ ")];
    spans.extend(theme::gradient_spans("ytmusic", &ACCENT));
    spans.push(Span::raw("   "));
    let browse = [(View::Browse, "Browse", "")];
    let tabs = [
        (View::Search, "Search", "1"),
        (View::Queue, "Queue", "2"),
        (View::Lyrics, "Lyrics", "3"),
        (View::Library, "Library", "4"),
    ];
    let shown = tabs
        .iter()
        .chain(browse.iter().filter(|_| state.view == View::Browse));
    for (view, label, key) in shown {
        let text = format!(" {label} {key}").trim_end().to_owned() + " ";
        spans.push(if *view == state.view {
            Span::styled(text, bold(BASE).bg(theme::color(MAUVE)))
        } else {
            Span::styled(text, fg(SUBTEXT))
        });
        spans.push(Span::raw(" "));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);

    let mut right = Vec::new();
    let roomy = area.width >= 90;
    if roomy && state.playback.status == PlayStatus::Playing {
        let bars: String = (0..4)
            .map(|i| theme::cycle(&theme::EQ, state.tick + i * 2, 3))
            .collect();
        right.push(Span::styled(format!("{bars}  "), fg(GREEN)));
    }
    right.push(account_status(state));
    right.push(Span::styled(if roomy { "  ? help " } else { " " }, dim()));
    let right = Line::from(right);
    let width = u16::try_from(right.width()).unwrap_or(u16::MAX);
    let [_, right_area] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(width)]).areas(area);
    frame.render_widget(Paragraph::new(right), right_area);
}

fn account_status(state: &State) -> Span<'static> {
    match state.auth {
        AuthStatus::LoggedIn => Span::styled("● signed in", fg(GREEN)),
        AuthStatus::LoggedOut => Span::styled("○ guest", dim()),
        AuthStatus::Checking => Span::styled(
            format!("{} checking", theme::spinner(state.tick)),
            fg(PEACH),
        ),
        AuthStatus::Expired => Span::styled("! session expired", bold(YELLOW)),
    }
}

fn toast(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let Some(t) = &state.toast else { return };
    let age = t.since.elapsed();
    if age >= theme::TOAST_TTL {
        return;
    }
    let fade_start = theme::TOAST_TTL.saturating_sub(std::time::Duration::from_millis(600));
    let fade = age.saturating_sub(fade_start).as_millis() * 1000 / 600;
    let fade = u16::try_from(fade.min(1000)).unwrap_or(1000);
    let base = if t.level == ToastLevel::Error {
        RED
    } else {
        SKY
    };
    let color = theme::mix(base, BASE, fade);
    let text = Line::styled(t.text.as_str(), bold(theme::mix(TEXT, BASE, fade)));
    let width = u16::try_from(text.width() + 4)
        .unwrap_or(u16::MAX)
        .min(area.width);
    let rect = Rect::new(
        area.right().saturating_sub(width + 1),
        area.bottom().saturating_sub(6),
        width,
        3,
    );
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(color))
        .style(ratatui::style::Style::new().bg(theme::color(SURFACE)));
    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(text).centered().block(block), rect);
}

const HELP: &[(&str, &str)] = &[
    ("/", "focus search"),
    ("Tab", "cycle kind / section"),
    ("1 2 3 4", "switch view"),
    ("L", "google account"),
    ("j k ↑ ↓", "move"),
    ("g G", "top / bottom"),
    ("Enter", "play / open"),
    ("a / A", "add / add all"),
    ("Esc ⌫", "back"),
    ("Space", "play / pause"),
    ("n / p", "next / previous"),
    ("← →", "seek ∓5s"),
    ("+ -", "volume"),
    ("s", "shuffle"),
    ("r", "repeat off/all/one"),
    ("R", "start radio"),
    ("o", "toggle autoplay"),
    ("d", "queue: remove"),
    ("J / K", "queue: move down/up"),
    ("?", "this help"),
    ("q", "quit"),
];

fn help(frame: &mut Frame<'_>, area: Rect) {
    let per_col = HELP.len().div_ceil(2);
    let w = 70.min(area.width);
    let h = (u16::try_from(per_col).unwrap_or(0) + 4).min(area.height);
    let rect = area.centered(Constraint::Length(w), Constraint::Length(h));
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(PINK))
        .title(Line::styled(" Keys ", bold(MAUVE)))
        .title_bottom(Line::styled(" any key closes ", dim()).right_aligned())
        .style(ratatui::style::Style::new().bg(theme::color(SURFACE)));
    let inner = block.inner(rect).inner(Margin::new(2, 1));
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    let cols = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)])
        .flex(Flex::Start)
        .split(inner);
    for (col, area) in cols.iter().enumerate() {
        let lines: Vec<Line<'_>> = HELP
            .iter()
            .skip(col * per_col)
            .take(per_col)
            .map(|(k, d)| {
                Line::from(vec![
                    Span::styled(format!("{k:<9}"), bold(PEACH)),
                    Span::styled(*d, fg(TEXT)),
                ])
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), *area);
    }
}

fn pane<'a>(title: &str, sub: &str, active: bool) -> Block<'a> {
    let mut spans = vec![Span::styled(format!(" {title} "), bold(MAUVE))];
    if !sub.is_empty() {
        spans.push(Span::styled(format!("· {sub} "), dim()));
    }
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(if active { OVERLAY } else { SURFACE }))
        .title(Line::from(spans))
}

#[derive(Clone, Copy)]
enum Icon {
    Notes,
    Spinner,
    Lock,
}

const LOCK: [&str; 5] = [
    "  ▄▀▀▀▄  ",
    "  █   █  ",
    " ▄█████▄ ",
    " ██ ● ██ ",
    " ▀█████▀ ",
];

fn empty_state(
    frame: &mut Frame<'_>,
    area: Rect,
    tick: u64,
    (title, hint): (&str, &str),
    icon: Icon,
) {
    let mut lines: Vec<Line<'_>> = match icon {
        Icon::Notes => vec![Line::from(theme::gradient_spans("♪ ♫ ♪", &ACCENT))],
        Icon::Spinner => vec![Line::from(theme::gradient_spans(
            theme::spinner(tick),
            &ACCENT,
        ))],
        Icon::Lock => LOCK
            .iter()
            .enumerate()
            .map(|(i, row)| {
                Line::styled(
                    *row,
                    fg(theme::gradient(&ACCENT, theme::ratio(i, LOCK.len()))),
                )
            })
            .collect(),
    };
    lines.push(Line::default());
    lines.push(Line::styled(title.to_owned(), bold(TEXT)));
    lines.push(Line::styled(hint.to_owned(), fg(SUBTEXT)));
    let height = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let rect = area.centered(Constraint::Fill(1), Constraint::Length(height));
    frame.render_widget(Paragraph::new(lines).centered(), rect);
}
