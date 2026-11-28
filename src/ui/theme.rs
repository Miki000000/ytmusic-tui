//! Catppuccin-Mocha-like palette plus integer RGB gradient helpers.

use std::time::Duration;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

pub type Rgb = (u8, u8, u8);

pub const BASE: Rgb = (0x1e, 0x1e, 0x2e);
pub const SURFACE: Rgb = (0x31, 0x32, 0x44);
pub const OVERLAY: Rgb = (0x6c, 0x70, 0x86);
pub const SUBTEXT: Rgb = (0xa6, 0xad, 0xc8);
pub const TEXT: Rgb = (0xcd, 0xd6, 0xf4);
pub const MAUVE: Rgb = (0xcb, 0xa6, 0xf7);
pub const PINK: Rgb = (0xf5, 0xc2, 0xe7);
pub const PEACH: Rgb = (0xfa, 0xb3, 0x87);
pub const SKY: Rgb = (0x89, 0xdc, 0xeb);
pub const GREEN: Rgb = (0xa6, 0xe3, 0xa1);
pub const RED: Rgb = (0xf3, 0x8b, 0xa8);
pub const YELLOW: Rgb = (0xf9, 0xe2, 0xaf);

pub const ACCENT: [Rgb; 3] = [MAUVE, PINK, PEACH];
pub const SPECTRUM: [Rgb; 4] = [SKY, MAUVE, PINK, PEACH];

pub const TOAST_TTL: Duration = Duration::from_millis(3500);

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
pub const EQ: [&str; 6] = ["▂", "▄", "▆", "█", "▆", "▄"];

pub const fn color((r, g, b): Rgb) -> Color {
    Color::Rgb(r, g, b)
}

pub const fn fg(rgb: Rgb) -> Style {
    Style::new().fg(color(rgb))
}

pub const fn bold(rgb: Rgb) -> Style {
    fg(rgb).add_modifier(Modifier::BOLD)
}

pub const fn dim() -> Style {
    fg(OVERLAY)
}

pub fn cycle(items: &[&'static str], tick: u64, div: u64) -> &'static str {
    let idx = usize::try_from(tick / div).map_or(0, |t| t % items.len());
    items.get(idx).copied().unwrap_or_default()
}

pub fn spinner(tick: u64) -> &'static str {
    cycle(&SPINNER, tick, 2)
}

fn lerp(a: u8, b: u8, permille: u16) -> u8 {
    let t = u32::from(permille.min(1000));
    let v = (u32::from(a) * (1000 - t) + u32::from(b) * t) / 1000;
    u8::try_from(v).unwrap_or(u8::MAX)
}

pub fn mix(a: Rgb, b: Rgb, permille: u16) -> Rgb {
    (
        lerp(a.0, b.0, permille),
        lerp(a.1, b.1, permille),
        lerp(a.2, b.2, permille),
    )
}

/// `permille` in 0..=1000 along the stops, evenly spaced.
pub fn gradient(stops: &[Rgb], permille: u16) -> Rgb {
    let segs = stops.len().saturating_sub(1).max(1);
    let scaled = usize::from(permille.min(1000)) * segs;
    let i = (scaled / 1000).min(segs - 1);
    let local = u16::try_from(scaled - i * 1000).unwrap_or(1000);
    let a = stops.get(i).copied().unwrap_or(TEXT);
    let b = stops.get(i + 1).copied().unwrap_or(a);
    mix(a, b, local)
}

/// Position `pos` of `len` as permille.
pub fn ratio(pos: usize, len: usize) -> u16 {
    let last = len.saturating_sub(1).max(1);
    u16::try_from((pos * 1000 / last).min(1000)).unwrap_or(1000)
}

pub fn gradient_spans(text: &str, stops: &[Rgb]) -> Vec<Span<'static>> {
    let len = text.chars().count();
    text.chars()
        .enumerate()
        .map(|(i, c)| Span::styled(c.to_string(), bold(gradient(stops, ratio(i, len)))))
        .collect()
}

/// Display-width truncation that ends in `…` when `s` does not fit in `max` columns.
pub fn ellipsize(s: &str, max: usize) -> String {
    if Span::raw(s).width() <= max {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut used = 1;
    let mut buf = [0; 4];
    for c in s.chars() {
        used += Span::raw(&*c.encode_utf8(&mut buf)).width();
        if used > max {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// Wraps at a word boundary onto at most two lines, ellipsizing the second.
pub fn wrap2(s: &str, max: usize) -> Vec<String> {
    if Span::raw(s).width() <= max {
        return vec![s.to_owned()];
    }
    let mut used = 0;
    let mut cut = 0;
    let mut last_space = None;
    for (i, c) in s.char_indices() {
        used += Span::raw(c.to_string()).width();
        if used > max {
            break;
        }
        if c == ' ' {
            last_space = Some(i);
        }
        cut = i + c.len_utf8();
    }
    let at = last_space.filter(|_| cut > 0).unwrap_or(cut);
    let (head, tail) = s.split_at(at);
    vec![
        head.trim_end().to_owned(),
        ellipsize(tail.trim_start(), max),
    ]
}

/// `v` in 0..=1 scaled onto `0..=max`, rounded.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=max before the cast"
)]
pub fn scaled(v: f32, max: u16) -> u16 {
    (v.clamp(0.0, 1.0) * f32::from(max)).round() as u16
}

pub fn fmt_time(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub fn fmt_count(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{}.{}K", n / 1000, n % 1000 / 100),
        _ => format!("{}.{}M", n / 1_000_000, n % 1_000_000 / 100_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_hits_endpoints_and_midpoint() {
        assert_eq!(gradient(&ACCENT, 0), MAUVE);
        assert_eq!(gradient(&ACCENT, 500), PINK);
        assert_eq!(gradient(&ACCENT, 1000), PEACH);
    }

    #[test]
    fn formats() {
        assert_eq!(fmt_time(Duration::from_secs(125)), "2:05");
        assert_eq!(fmt_count(1_234_567), "1.2M");
    }
}
