use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::symbols::Marker;
use ratatui::widgets::canvas::{Canvas, Line};

use super::theme::{self, BASE, Rgb, SPECTRUM};
use crate::state::State;

const BLOCKS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
const WAVE_ROWS: u16 = 3;
const WAVE_MIN_HEIGHT: u16 = 7;
const SIMULATED_MIN_WIDTH: u16 = 24;
const SIMULATED_INSET: u16 = 12;
const WIDE_MIN_WIDTH: u16 = 100;
const WIDE_SLOT: u16 = 3;
const REFLECTION_PERMILLE: u16 = 650;
const BLOCK_LEVELS: u16 = 8;
const TOP_BLOCK: usize = 7;
const AMP_FLOOR: f64 = 0.1;
const AMP_RANGE: f64 = 0.9;
const ENERGY_GAIN: f32 = 2.4;
const PHASE_PERIOD: u64 = 100_000;
const PHASE_SPEED: f64 = 0.12;
const PRIMARY_MIX: f64 = 0.6;
const PRIMARY_FREQ: f64 = 0.22;
const SECONDARY_MIX: f64 = 0.4;
const SECONDARY_FREQ: f64 = 0.09;
const SECONDARY_DRIFT: f64 = 0.6;

fn to_f32(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX))
}

fn band_peak(spectrum: &[f32], i: usize, count: usize) -> f32 {
    if spectrum.is_empty() {
        return 0.0;
    }
    let start = (i * spectrum.len() / count).min(spectrum.len().saturating_sub(1));
    let end = ((i + 1) * spectrum.len() / count).clamp(start + 1, spectrum.len());
    spectrum
        .get(start..end)
        .map_or(0.0, |band| band.iter().copied().fold(0.0, f32::max))
}

pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &State) {
    if area.is_empty() {
        return;
    }
    frame
        .buffer_mut()
        .set_style(area, Style::new().bg(theme::color(BASE)));
    let wave_h = if area.height >= WAVE_MIN_HEIGHT {
        WAVE_ROWS
    } else {
        0
    };
    let up_h = (area.height - wave_h).div_ceil(2);
    let down_h = area.height - wave_h - up_h;
    bars(frame, area, [up_h, wave_h, down_h], &state.spectrum);
    if wave_h > 0 {
        let wave = Rect::new(area.x, area.y + up_h, area.width, wave_h);
        wave_band(frame, wave, state);
    }
    if !state.spectrum_live && area.width > SIMULATED_MIN_WIDTH {
        let label = "◌ simulated";
        let x = area.right().saturating_sub(SIMULATED_INSET);
        frame
            .buffer_mut()
            .set_string(x, area.y, label, theme::dim());
    }
}

fn bars(frame: &mut Frame<'_>, area: Rect, [up_h, wave_h, down_h]: [u16; 3], spectrum: &[f32]) {
    let slot: u16 = if area.width >= WIDE_MIN_WIDTH {
        WIDE_SLOT
    } else {
        2
    };
    let count = usize::from((area.width + 1) / slot).max(1);
    let used = u16::try_from(count).unwrap_or(u16::MAX) * slot - 1;
    let x0 = area.x + area.width.saturating_sub(used) / 2;
    let axis_top = area.y + up_h;
    let axis_bottom = axis_top + wave_h;
    let buf = frame.buffer_mut();
    for i in 0..count {
        let color = theme::gradient(&SPECTRUM, theme::ratio(i, count));
        let dimmed = theme::mix(color, BASE, REFLECTION_PERMILLE);
        let level = band_peak(spectrum, i, count);
        let eighths = theme::scaled(level, up_h.max(down_h).saturating_mul(BLOCK_LEVELS)).max(1);
        let x = x0 + u16::try_from(i).unwrap_or(0) * slot;
        for dx in 0..slot - 1 {
            for row in 0..up_h {
                let fill = eighths.saturating_sub(row * BLOCK_LEVELS).min(BLOCK_LEVELS);
                if let Some(cell) = buf.cell_mut((x + dx, axis_top - 1 - row)) {
                    paint(cell, fill, Half::Upper, color);
                }
            }
            for row in 0..down_h {
                let fill = eighths.saturating_sub(row * BLOCK_LEVELS).min(BLOCK_LEVELS);
                if let Some(cell) = buf.cell_mut((x + dx, axis_bottom + row)) {
                    paint(cell, fill, Half::Lower, dimmed);
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Half {
    Upper,
    Lower,
}

/// Lower-half cells fill from the top, so they invert a bottom-anchored block.
fn paint(cell: &mut ratatui::buffer::Cell, fill: u16, half: Half, color: Rgb) {
    let Some(idx) = usize::from(fill).checked_sub(1) else {
        return;
    };
    if half == Half::Lower && fill < BLOCK_LEVELS {
        let inverse = BLOCKS.get(TOP_BLOCK - idx - 1).copied().unwrap_or(" ");
        let cell = cell.set_symbol(inverse);
        cell.fg = theme::color(BASE);
        cell.bg = theme::color(color);
    } else {
        let cell = cell.set_symbol(BLOCKS.get(idx).copied().unwrap_or(" "));
        cell.fg = theme::color(color);
        cell.bg = theme::color(BASE);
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
    let amp = AMP_FLOOR + AMP_RANGE * f64::from((energy * ENERGY_GAIN).min(1.0));
    let phase = f64::from(u32::try_from(state.tick % PHASE_PERIOD).unwrap_or(0)) * PHASE_SPEED;
    let steps = area.width.saturating_mul(2).max(1);
    let y = |x: f64| {
        amp * (PRIMARY_MIX * (x * PRIMARY_FREQ + phase).sin()
            + SECONDARY_MIX * (x * SECONDARY_FREQ - phase * SECONDARY_DRIFT).sin())
    };
    let canvas = Canvas::default()
        .marker(Marker::Braille)
        .background_color(theme::color(BASE))
        .x_bounds([0.0, width])
        .y_bounds([-1.0, 1.0])
        .paint(move |ctx| {
            for step in 0..steps {
                let (x1, x2) = (f64::from(step) / 2.0, f64::from(step + 1) / 2.0);
                let stop = theme::ratio(usize::from(step), usize::from(steps));
                ctx.draw(&Line {
                    x1,
                    y1: y(x1),
                    x2,
                    y2: y(x2),
                    color: theme::color(theme::gradient(&SPECTRUM, stop)),
                });
            }
        });
    frame.render_widget(canvas, area);
}
