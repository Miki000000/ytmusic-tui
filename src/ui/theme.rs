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

pub const PERMILLE: u16 = 1000;
pub const EQ_TICKS_PER_FRAME: u64 = 3;
const SECS_PER_MIN: u64 = 60;
const SECS_PER_HOUR: u64 = 3600;
const THOUSAND: u64 = 1000;
const MILLION: u64 = 1_000_000;
const TENTHS: u64 = 10;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
pub const EQ: [&str; 6] = ["▂", "▄", "▆", "█", "▆", "▄"];

pub const fn color((red, green, blue): Rgb) -> Color {
    Color::Rgb(red, green, blue)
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

fn lerp(from: u8, to: u8, permille: u16) -> u8 {
    let full = u32::from(PERMILLE);
    let weight = u32::from(permille.min(PERMILLE));
    let value = (u32::from(from) * (full - weight) + u32::from(to) * weight) / full;
    u8::try_from(value).unwrap_or(u8::MAX)
}

pub fn mix(from: Rgb, to: Rgb, permille: u16) -> Rgb {
    (
        lerp(from.0, to.0, permille),
        lerp(from.1, to.1, permille),
        lerp(from.2, to.2, permille),
    )
}

pub fn gradient(stops: &[Rgb], permille: u16) -> Rgb {
    let segs = stops.len().saturating_sub(1).max(1);
    let full = usize::from(PERMILLE);
    let scaled = usize::from(permille.min(PERMILLE)) * segs;
    let i = (scaled / full).min(segs - 1);
    let local = u16::try_from(scaled - i * full).unwrap_or(PERMILLE);
    let from = stops.get(i).copied().unwrap_or(TEXT);
    let to = stops.get(i + 1).copied().unwrap_or(from);
    mix(from, to, local)
}

pub fn ratio(pos: usize, len: usize) -> u16 {
    let last = len.saturating_sub(1).max(1);
    let full = usize::from(PERMILLE);
    u16::try_from((pos * full / last).min(full)).unwrap_or(PERMILLE)
}

pub fn gradient_spans(text: &str, stops: &[Rgb]) -> Vec<Span<'static>> {
    let len = text.chars().count();
    text.chars()
        .enumerate()
        .map(|(i, c)| Span::styled(c.to_string(), bold(gradient(stops, ratio(i, len)))))
        .collect()
}

pub fn ellipsize(text: &str, max: usize) -> String {
    if Span::raw(text).width() <= max {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 1;
    let mut buf = [0; 4];
    for ch in text.chars() {
        used += Span::raw(&*ch.encode_utf8(&mut buf)).width();
        if used > max {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

pub fn wrap2(text: &str, max: usize) -> Vec<String> {
    if Span::raw(text).width() <= max {
        return vec![text.to_owned()];
    }
    let mut used = 0;
    let mut cut = 0;
    let mut last_space = None;
    for (i, ch) in text.char_indices() {
        used += Span::raw(ch.to_string()).width();
        if used > max {
            break;
        }
        if ch == ' ' {
            last_space = Some(i);
        }
        cut = i + ch.len_utf8();
    }
    let at = last_space.filter(|_| cut > 0).unwrap_or(cut);
    let (head, tail) = text.split_at(at);
    vec![
        head.trim_end().to_owned(),
        ellipsize(tail.trim_start(), max),
    ]
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=max before the cast"
)]
pub fn scaled(level: f32, max: u16) -> u16 {
    (level.clamp(0.0, 1.0) * f32::from(max)).round() as u16
}

pub fn fmt_time(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs >= SECS_PER_HOUR {
        format!(
            "{}:{:02}:{:02}",
            secs / SECS_PER_HOUR,
            secs / SECS_PER_MIN % SECS_PER_MIN,
            secs % SECS_PER_MIN
        )
    } else {
        format!("{}:{:02}", secs / SECS_PER_MIN, secs % SECS_PER_MIN)
    }
}

pub fn fmt_count(count: u64) -> String {
    match count {
        0..THOUSAND => count.to_string(),
        THOUSAND..MILLION => format!(
            "{}.{}K",
            count / THOUSAND,
            count % THOUSAND / (THOUSAND / TENTHS)
        ),
        _ => format!(
            "{}.{}M",
            count / MILLION,
            count % MILLION / (MILLION / TENTHS)
        ),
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
