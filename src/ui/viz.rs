//! Mirrored gradient spectrum with a flowing braille wave on the axis.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::symbols::Marker;
use ratatui::widgets::canvas::{Canvas, Line};

use super::theme::{self, BASE, Rgb, SPECTRUM};
use crate::state::State;

const BLOCKS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
const WAVE_ROWS: u16 = 3;

fn to_f32(n: usize) -> f32 {
    f32::from(u16::try_from(n).unwrap_or(u16::MAX))
}

fn band_peak(spectrum: &[f32], i: usize, n: usize) -> f32 {
    if spectrum.is_empty() {
        return 0.0;
    }
    let start = (i * spectrum.len() / n).min(spectrum.len().saturating_sub(1));
    let end = ((i + 1) * spectrum.len() / n).clamp(start + 1, spectrum.len());
    spectrum
        .get(start..end)
        .map_or(0.0, |s| s.iter().copied().fold(0.0, f32::max))
}

pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &State) {
    if area.is_empty() {
        return;
    }
    frame
        .buffer_mut()
        .set_style(area, Style::new().bg(theme::color(BASE)));
    let wave_h = if area.height >= 7 { WAVE_ROWS } else { 0 };
    let up_h = (area.height - wave_h).div_ceil(2);
    let down_h = area.height - wave_h - up_h;
    bars(frame, area, [up_h, wave_h, down_h], &state.spectrum);
    if wave_h > 0 {
        let wave = Rect::new(area.x, area.y + up_h, area.width, wave_h);
        wave_band(frame, wave, state);
    }
    if !state.spectrum_live && area.width > 24 {
        let label = "◌ simulated";
        let x = area.right().saturating_sub(12);
        frame
            .buffer_mut()
            .set_string(x, area.y, label, theme::dim());
    }
}

fn bars(frame: &mut Frame<'_>, area: Rect, [up_h, wave_h, down_h]: [u16; 3], spectrum: &[f32]) {
    let slot: u16 = if area.width >= 100 { 3 } else { 2 };
    let n = usize::from((area.width + 1) / slot).max(1);
    let used = u16::try_from(n).unwrap_or(u16::MAX) * slot - 1;
    let x0 = area.x + area.width.saturating_sub(used) / 2;
    let axis_top = area.y + up_h;
    let axis_bottom = axis_top + wave_h;
    let buf = frame.buffer_mut();
    for i in 0..n {
        let color = theme::gradient(&SPECTRUM, theme::ratio(i, n));
        let dimmed = theme::mix(color, BASE, 650);
        let level = band_peak(spectrum, i, n);
        let eighths = theme::scaled(level, up_h.max(down_h).saturating_mul(8)).max(1);
        let x = x0 + u16::try_from(i).unwrap_or(0) * slot;
        for dx in 0..slot - 1 {
            for r in 0..up_h {
                let fill = eighths.saturating_sub(r * 8).min(8);
                if let Some(cell) = buf.cell_mut((x + dx, axis_top - 1 - r)) {
                    paint(cell, fill, false, color);
                }
            }
            for r in 0..down_h {
                let fill = eighths.saturating_sub(r * 8).min(8);
                if let Some(cell) = buf.cell_mut((x + dx, axis_bottom + r)) {
                    paint(cell, fill, true, dimmed);
                }
            }
        }
    }
}

/// Lower-half cells fill from the top, so they invert a bottom-anchored block.
fn paint(cell: &mut ratatui::buffer::Cell, fill: u16, reflected: bool, color: Rgb) {
    let Some(idx) = usize::from(fill).checked_sub(1) else {
        return;
    };
    if reflected && fill < 8 {
        let inverse = BLOCKS.get(7 - idx - 1).copied().unwrap_or(" ");
        cell.set_symbol(inverse)
            .set_style(Style::new().fg(theme::color(BASE)).bg(theme::color(color)));
    } else {
        cell.set_symbol(BLOCKS.get(idx).copied().unwrap_or(" "))
            .set_style(theme::fg(color).bg(theme::color(BASE)));
    }
}

#[expect(
    clippy::suboptimal_flops,
    reason = "cosmetic curve, fused multiply-add buys nothing"
)]
fn wave_band(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let width = f64::from(area.width);
    let energy = if state.spectrum.is_empty() {
        0.0
    } else {
        state.spectrum.iter().sum::<f32>() / to_f32(state.spectrum.len())
    };
    let amp = 0.1 + 0.9 * f64::from((energy * 2.4).min(1.0));
    let phase = f64::from(u32::try_from(state.tick % 100_000).unwrap_or(0)) * 0.12;
    let steps = area.width.saturating_mul(2).max(1);
    let y = |x: f64| amp * (0.6 * (x * 0.22 + phase).sin() + 0.4 * (x * 0.09 - phase * 0.6).sin());
    let canvas = Canvas::default()
        .marker(Marker::Braille)
        .background_color(theme::color(BASE))
        .x_bounds([0.0, width])
        .y_bounds([-1.0, 1.0])
        .paint(move |ctx| {
            for s in 0..steps {
                let (x1, x2) = (f64::from(s) / 2.0, f64::from(s + 1) / 2.0);
                let t = theme::ratio(usize::from(s), usize::from(steps));
                ctx.draw(&Line {
                    x1,
                    y1: y(x1),
                    x2,
                    y2: y(x2),
                    color: theme::color(theme::gradient(&SPECTRUM, t)),
                });
            }
        });
    frame.render_widget(canvas, area);
}
