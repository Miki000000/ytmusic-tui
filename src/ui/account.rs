use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, List, ListItem, Paragraph, Wrap};

use super::theme::{
    self, BASE, GREEN, MAUVE, PEACH, PINK, RED, SKY, SUBTEXT, SURFACE, TEXT, YELLOW, bold, dim, fg,
};
use crate::state::{AccountPopup, AuthStatus, Data, ViewState};

const NOTE: &str = "Uses your browser's YouTube Music session (yt-dlp). Make sure you're signed in at music.youtube.com";

fn brand(arg: &str) -> theme::Rgb {
    match arg.split(':').next().unwrap_or_default() {
        "firefox" => PEACH,
        "chrome" => YELLOW,
        "chromium" => SKY,
        "brave" => RED,
        "edge" => GREEN,
        "vivaldi" => PINK,
        _ => MAUVE,
    }
}

const POPUP_WIDTH: u16 = 64;
const NOTE_WIDE_MIN_WIDTH: u16 = 60;
const NOTE_NARROW_HEIGHT: u16 = 3;
const CHROME_HEIGHT: u16 = 7;

pub fn draw(frame: &mut Frame<'_>, area: Rect, data: &Data, view: &mut ViewState) {
    let auth = data.auth;
    let tick = data.tick;
    let Some(acc) = data.account.as_ref() else {
        return;
    };
    let logged_in = auth == AuthStatus::LoggedIn;
    let hint_h = u16::from(acc.sources.is_empty()) * 2;
    let rows = acc.sources.len() + usize::from(logged_in);
    let list_h = u16::try_from(rows).unwrap_or(0);
    let width = POPUP_WIDTH.min(area.width);
    let note_h = if width >= NOTE_WIDE_MIN_WIDTH {
        2
    } else {
        NOTE_NARROW_HEIGHT
    };
    let height = (list_h + hint_h + note_h + CHROME_HEIGHT).min(area.height);
    let rect = area.centered(Constraint::Length(width), Constraint::Length(height));
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(PINK))
        .title(Line::styled(" Google account ", bold(MAUVE)))
        .title_bottom(Line::styled(" ↵ select · Esc close ", dim()).right_aligned())
        .style(Style::new().bg(theme::color(SURFACE)));
    let inner = block.inner(rect).inner(Margin::new(2, 1));
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    let [status, _, body, _, note] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(note_h),
    ])
    .areas(inner);
    let status_line = match auth {
        AuthStatus::LoggedIn => Line::styled("● Signed in", bold(GREEN)),
        AuthStatus::Checking => {
            Line::styled(format!("{} Checking…", theme::spinner(tick)), fg(PEACH))
        }
        AuthStatus::Expired => Line::styled("! Session expired — sign in again", bold(YELLOW)),
        AuthStatus::LoggedOut => Line::styled("○ Not signed in", dim()),
    };
    frame.render_widget(Paragraph::new(status_line), status);
    option_rows(frame, body, data, view, auth == AuthStatus::LoggedIn);
    frame.render_widget(
        Paragraph::new(NOTE)
            .style(fg(SUBTEXT))
            .wrap(Wrap { trim: true }),
        note,
    );
}

fn option_rows(
    frame: &mut Frame<'_>,
    body: Rect,
    data: &Data,
    view: &mut ViewState,
    logged_in: bool,
) {
    let tick = data.tick;
    let Some(acc) = data.account.as_ref() else {
        return;
    };
    let hint_h = u16::from(acc.sources.is_empty()) * 2;
    if acc.busy {
        let name = view
            .account_list
            .selected()
            .and_then(|i| acc.sources.get(i))
            .map_or("browser", |src| src.label.as_str());
        let line = Line::from(vec![
            Span::styled(format!("{} ", theme::spinner(tick)), bold(PEACH)),
            Span::styled(format!("Importing cookies from {name}…"), fg(TEXT)),
        ]);
        frame.render_widget(Paragraph::new(line), body);
        return;
    }
    let [hint, body] =
        Layout::vertical([Constraint::Length(hint_h), Constraint::Min(0)]).areas(body);
    if hint_h > 0 {
        let msg = "No browser found. Use: ytmusic-tui login --cookies <file>";
        frame.render_widget(
            Paragraph::new(msg)
                .style(fg(YELLOW))
                .wrap(Wrap { trim: true }),
            hint,
        );
    }
    frame.render_stateful_widget(source_list(acc, logged_in), body, &mut view.account_list);
}

fn source_list(acc: &AccountPopup, logged_in: bool) -> List<'static> {
    let mut items: Vec<ListItem<'static>> = acc
        .sources
        .iter()
        .map(|src| {
            ListItem::new(Line::from(vec![
                Span::styled("◉ ", fg(brand(&src.arg))),
                Span::styled(src.label.clone(), fg(TEXT)),
            ]))
        })
        .collect();
    if logged_in {
        items.push(ListItem::new(Line::from(vec![
            Span::styled("⏻ ", fg(RED)),
            Span::styled("Log out", bold(RED)),
        ])));
    }
    List::new(items)
        .highlight_style(Style::new().bg(theme::color(BASE)).bold())
        .highlight_symbol(Line::styled("▌ ", fg(MAUVE)))
}
