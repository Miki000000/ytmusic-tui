mod account;
mod home;
mod lists;
mod player;
mod theme;
mod viz;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Margin, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use self::theme::{
    ACCENT, BASE, GREEN, MAUVE, OVERLAY, PEACH, PINK, RED, SKY, SUBTEXT, SURFACE, TEXT, YELLOW,
    bold, dim, fg,
};
use crate::state::{AuthStatus, Data, PlayStatus, ToastLevel, View, ViewState};

const MIN_WIDTH: u16 = 40;
const MIN_HEIGHT: u16 = 10;
const CARD_WIDTH: u16 = 34;
const CARD_MIN_MAIN_WIDTH: u16 = 90;
const ROOMY_WIDTH: u16 = 90;
const HELP_WIDTH: u16 = 84;
const VIZ_TALL_HEIGHT: u16 = 34;
const VIZ_MEDIUM_HEIGHT: u16 = 26;
const VIZ_SHORT_HEIGHT: u16 = 20;
const VIZ_TALL_ROWS: u16 = 9;
const VIZ_MEDIUM_ROWS: u16 = 6;
const VIZ_SHORT_ROWS: u16 = 4;
const EQ_BARS: u64 = 4;
const TOAST_FADE: std::time::Duration = std::time::Duration::from_millis(600);
const TOAST_PADDING: usize = 4;
const TOAST_BOTTOM_MARGIN: u16 = 6;
const TOAST_HEIGHT: u16 = 3;

pub fn draw(frame: &mut Frame<'_>, data: &Data, view: &mut ViewState) {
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
        VIZ_TALL_HEIGHT.. => VIZ_TALL_ROWS,
        VIZ_MEDIUM_HEIGHT..VIZ_TALL_HEIGHT => VIZ_MEDIUM_ROWS,
        VIZ_SHORT_HEIGHT..VIZ_MEDIUM_HEIGHT => VIZ_SHORT_ROWS,
        _ => 0,
    };
    let [header, main, viz, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(5),
        Constraint::Length(viz_h),
        Constraint::Length(2),
    ])
    .areas(area.inner(Margin::new(1, 0)));

    header_bar(frame, header, data);
    if main.width >= CARD_MIN_MAIN_WIDTH {
        let [list, card] =
            Layout::horizontal([Constraint::Min(0), Constraint::Length(CARD_WIDTH)]).areas(main);
        lists::draw(frame, list, data, view);
        player::card(frame, card, data, view);
    } else {
        lists::draw(frame, main, data, view);
    }
    viz::draw(frame, viz, data);
    player::bar(frame, footer, data);
    toast(frame, area, data);
    if data.show_help {
        help(frame, area);
    }
    account::draw(frame, area, data, view);
}

fn header_bar(frame: &mut Frame<'_>, area: Rect, data: &Data) {
    let mut spans = vec![Span::raw(" ♫ ")];
    spans.extend(theme::gradient_spans("ytmusic", &ACCENT));
    spans.push(Span::raw("   "));
    let browse = [(View::Browse, "Browse", "")];
    let tabs = [
        (View::Home, "Home", "1"),
        (View::Search, "Search", "2"),
        (View::Queue, "Queue", "3"),
        (View::Lyrics, "Lyrics", "4"),
        (View::Library, "Library", "5"),
    ];
    let shown = tabs
        .iter()
        .chain(browse.iter().filter(|_| data.view == View::Browse));
    for (view, label, key) in shown {
        let text = format!(" {label} {key}").trim_end().to_owned() + " ";
        spans.push(if *view == data.view {
            Span::styled(text, bold(BASE).bg(theme::color(MAUVE)))
        } else {
            Span::styled(text, fg(SUBTEXT))
        });
        spans.push(Span::raw(" "));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);

    let mut right = Vec::new();
    let roomy = area.width >= ROOMY_WIDTH;
    if roomy && data.playback.status == PlayStatus::Playing {
        let bars: String = (0..EQ_BARS)
            .map(|i| theme::cycle(&theme::EQ, data.tick + i * 2, theme::EQ_TICKS_PER_FRAME))
            .collect();
        right.push(Span::styled(format!("{bars}  "), fg(GREEN)));
    }
    right.push(account_status(data));
    right.push(Span::styled(if roomy { "  ? help " } else { " " }, dim()));
    let right = Line::from(right);
    let width = u16::try_from(right.width()).unwrap_or(u16::MAX);
    let [_, right_area] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(width)]).areas(area);
    frame.render_widget(Paragraph::new(right), right_area);
}

fn account_status(data: &Data) -> Span<'static> {
    match data.auth {
        AuthStatus::LoggedIn => Span::styled("● signed in", fg(GREEN)),
        AuthStatus::LoggedOut => Span::styled("○ guest", dim()),
        AuthStatus::Checking => {
            Span::styled(format!("{} checking", theme::spinner(data.tick)), fg(PEACH))
        }
        AuthStatus::Expired => Span::styled("! session expired", bold(YELLOW)),
    }
}

fn toast(frame: &mut Frame<'_>, area: Rect, data: &Data) {
    let Some(note) = &data.toast else { return };
    let age = note.since.elapsed();
    if age >= theme::TOAST_TTL {
        return;
    }
    let fade_start = theme::TOAST_TTL.saturating_sub(TOAST_FADE);
    let fade = age.saturating_sub(fade_start).as_millis() * u128::from(theme::PERMILLE)
        / TOAST_FADE.as_millis();
    let fade = u16::try_from(fade.min(u128::from(theme::PERMILLE))).unwrap_or(theme::PERMILLE);
    let base = if note.level == ToastLevel::Error {
        RED
    } else {
        SKY
    };
    let color = theme::mix(base, BASE, fade);
    let text = Line::styled(note.text.as_str(), bold(theme::mix(TEXT, BASE, fade)));
    let width = u16::try_from(text.width() + TOAST_PADDING)
        .unwrap_or(u16::MAX)
        .min(area.width);
    let rect = Rect::new(
        area.right().saturating_sub(width + 1),
        area.bottom().saturating_sub(TOAST_BOTTOM_MARGIN),
        width,
        TOAST_HEIGHT,
    );
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(color))
        .style(ratatui::style::Style::new().bg(theme::color(SURFACE)));
    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(text).centered().block(block), rect);
}

type Group = (&'static str, &'static [(&'static str, &'static str)]);

const HELP_LEFT: &[Group] = &[
    (
        "Global",
        &[
            ("/", "focus search box"),
            ("1 2 3 4 5", "switch view"),
            ("L", "Google account"),
            ("?  q", "help · quit (Ctrl-C)"),
        ],
    ),
    (
        "Playback",
        &[
            ("Space", "play / pause"),
            ("n  p", "next / previous"),
            ("←  →", "seek ∓5s"),
            ("+  -", "volume"),
            ("s r o", "shuffle/repeat/autoplay"),
            ("R", "create mix from selection"),
        ],
    ),
    (
        "Lists  (all views)",
        &[
            ("j k ↑ ↓", "move"),
            ("g  G", "top / bottom"),
            ("Enter", "play + mix (Search/Home) · open"),
            ("a", "add to queue"),
            ("Esc ⌫", "back"),
        ],
    ),
];

const HELP_RIGHT: &[Group] = &[
    (
        "Search",
        &[
            ("Tab ⇧Tab", "cycle Songs/Albums/…"),
            ("Enter", "submit (in box)"),
            ("Esc", "leave box · clear results"),
            ("← → Home", "cursor  (End too)"),
            ("Del ⌫", "erase"),
            ("", "no query shows the empty state"),
        ],
    ),
    (
        "Per view",
        &[
            ("Tab ⇧Tab", "Home/Library: cycle section"),
            ("Enter Esc", "Playlists: open / close"),
            ("A", "Browse: add all"),
            ("d", "Queue: remove"),
            ("J  K", "Queue: move down / up"),
            ("j  k", "Lyrics: scroll"),
        ],
    ),
    (
        "Account popup  (L)",
        &[
            ("j k ↑ ↓", "move"),
            ("Enter", "log in / out"),
            ("Esc  q", "close"),
        ],
    ),
];

fn help_lines(groups: &[Group]) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (i, (title, rows)) in groups.iter().enumerate() {
        if i > 0 {
            lines.push(Line::default());
        }
        lines.push(Line::styled(*title, bold(MAUVE)));
        for (key, desc) in *rows {
            lines.push(Line::from(vec![
                Span::styled(format!("{key:<9} "), bold(PEACH)),
                Span::styled(*desc, if key.is_empty() { dim() } else { fg(TEXT) }),
            ]));
        }
    }
    lines
}

fn help(frame: &mut Frame<'_>, area: Rect) {
    let (left, right) = (help_lines(HELP_LEFT), help_lines(HELP_RIGHT));
    let tall = u16::try_from(left.len().max(right.len())).unwrap_or(u16::MAX);
    let width = HELP_WIDTH.min(area.width);
    let height = (tall + 2).min(area.height);
    let rect = area.centered(Constraint::Length(width), Constraint::Length(height));
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(PINK))
        .title(Line::styled(" Keys ", bold(MAUVE)))
        .title_bottom(Line::styled(" any key closes ", dim()).right_aligned())
        .style(ratatui::style::Style::new().bg(theme::color(SURFACE)));
    let inner = block.inner(rect).inner(Margin::new(2, 0));
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    let [lcol, rcol] = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)])
        .spacing(2)
        .areas(inner);
    frame.render_widget(Paragraph::new(left), lcol);
    frame.render_widget(Paragraph::new(right), rcol);
}

#[derive(Clone, Copy)]
enum Border {
    Bright,
    Muted,
}

impl From<bool> for Border {
    fn from(bright: bool) -> Self {
        if bright { Self::Bright } else { Self::Muted }
    }
}

fn pane<'a>(title: &str, sub: &str, border: impl Into<Border>) -> Block<'a> {
    let mut spans = vec![Span::styled(format!(" {title} "), bold(MAUVE))];
    if !sub.is_empty() {
        spans.push(Span::styled(format!("· {sub} "), dim()));
    }
    let color = match border.into() {
        Border::Bright => OVERLAY,
        Border::Muted => SURFACE,
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(color))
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
