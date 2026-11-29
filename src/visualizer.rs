use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Instant;

use libpulse_binding::def::BufferAttr;
use libpulse_binding::sample::{Format, Spec};
use libpulse_binding::stream::Direction;
use libpulse_simple_binding::Simple;
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

const RATE: u32 = 44_100;
const FFT_SIZE: usize = 2048;
const RING_SIZE: usize = FFT_SIZE * 2;
const F_MIN: f32 = 50.0;
const F_MAX: f32 = 16_000.0;
const BIN_HZ: f32 = 44_100.0 / 2048.0;
const RANGE_DB: f32 = 45.0;
const PEAK_FLOOR_DB: f32 = -40.0;
const PEAK_DECAY_DB_PER_S: f32 = 4.0;
const TILT_DB_PER_OCTAVE: f32 = 3.0;
const ATTACK: f32 = 0.65;
const GRAVITY: f32 = 7.0;
const FRAGSIZE_BYTES: u32 = 2048;

#[expect(clippy::cast_precision_loss, reason = "small counts")]
const fn f(i: usize) -> f32 {
    i as f32
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "callers pass non-negative, in-range bin positions"
)]
const fn idx(x: f32) -> usize {
    x as usize
}

struct Ring {
    buf: [f32; RING_SIZE],
    pos: usize,
}

impl Ring {
    fn push(&mut self, sample: f32) {
        if let Some(slot) = self.buf.get_mut(self.pos) {
            *slot = sample;
        }
        self.pos = (self.pos + 1) % RING_SIZE;
    }

    fn latest(&self, out: &mut [f32; FFT_SIZE]) {
        let (newer, older) = self.buf.split_at(self.pos);
        for (o, &s) in out.iter_mut().zip(older.iter().chain(newer).skip(FFT_SIZE)) {
            *o = s;
        }
    }
}

struct Shared {
    ring: Mutex<Ring>,
    live: AtomicBool,
}

fn capture(shared: &Arc<Shared>) {
    let spec = Spec {
        format: Format::FLOAT32NE,
        channels: 2,
        rate: RATE,
    };
    let attr = BufferAttr {
        maxlength: u32::MAX,
        tlength: u32::MAX,
        prebuf: u32::MAX,
        minreq: u32::MAX,
        fragsize: FRAGSIZE_BYTES,
    };
    let Ok(stream) = Simple::new(
        None,
        "ytmusic-tui",
        Direction::Record,
        Some("@DEFAULT_MONITOR@"),
        "visualizer",
        &spec,
        None,
        Some(&attr),
    ) else {
        return;
    };
    shared.live.store(true, Ordering::Relaxed);
    let mut bytes = [0_u8; FRAGSIZE_BYTES as usize];
    // The owning Visualizer holds the only other Arc, so a count of 1 means it was dropped.
    while Arc::strong_count(shared) > 1 && stream.read(&mut bytes).is_ok() {
        let mut ring = shared.ring.lock().unwrap_or_else(PoisonError::into_inner);
        for &[a, b, c, d, e, g, h, i] in bytes.as_chunks::<8>().0 {
            let l = f32::from_ne_bytes([a, b, c, d]);
            let r = f32::from_ne_bytes([e, g, h, i]);
            ring.push(l.midpoint(r));
        }
    }
    shared.live.store(false, Ordering::Relaxed);
}

struct Band {
    lo: f32,
    hi: f32,
    tilt_db: f32,
}

struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    buf: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    samples: Box<[f32; FFT_SIZE]>,
    bands: Vec<Band>,
    peak_db: f32,
}

impl Analyzer {
    fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(FFT_SIZE);
        let window = (0..FFT_SIZE)
            .map(|i| 0.5 * (1.0 - (TAU * f(i) / f(FFT_SIZE - 1)).cos()))
            .collect();
        Self {
            scratch: vec![Complex::default(); fft.get_inplace_scratch_len()],
            fft,
            window,
            buf: vec![Complex::default(); FFT_SIZE],
            samples: Box::new([0.0; FFT_SIZE]),
            bands: Vec::new(),
            peak_db: PEAK_FLOOR_DB,
        }
    }

    fn layout(&mut self, n: usize) {
        let ratio = F_MAX / F_MIN;
        let edge = |k: usize| F_MIN * ratio.powf(f(k) / f(n));
        self.bands.clear();
        self.bands.extend((0..n).map(|k| {
            let (lo, hi) = (edge(k), edge(k + 1));
            Band {
                lo: lo / BIN_HZ,
                hi: hi / BIN_HZ,
                tilt_db: TILT_DB_PER_OCTAVE * ((lo * hi).sqrt() / 1000.0).log2(),
            }
        }));
    }

    fn analyze(&mut self, out: &mut [f32], dt: f32) {
        if self.bands.len() != out.len() {
            self.layout(out.len());
        }
        for ((c, &w), &s) in self
            .buf
            .iter_mut()
            .zip(&self.window)
            .zip(self.samples.iter())
        {
            *c = Complex::new(s * w, 0.0);
        }
        self.fft
            .process_with_scratch(&mut self.buf, &mut self.scratch);

        // A full-scale sine under a Hann window peaks at FFT_SIZE / 4, so scale by its inverse.
        let norm = 4.0 / f(FFT_SIZE);
        let last = FFT_SIZE / 2 - 1;
        let mag = |i: usize| self.buf.get(i.min(last)).map_or(0.0, |c| c.norm() * norm);
        let mut frame_peak = f32::MIN;
        for (o, b) in out.iter_mut().zip(&self.bands) {
            let m = if b.hi - b.lo < 1.0 {
                let c = (b.lo * b.hi).sqrt();
                let i = idx(c);
                let t = c - f(i);
                mag(i).mul_add(1.0 - t, mag(i + 1) * t)
            } else {
                (idx(b.lo.ceil())..=idx(b.hi)).map(mag).fold(0.0, f32::max)
            };
            *o = 20.0_f32.mul_add((m + 1e-9).log10(), b.tilt_db);
            frame_peak = frame_peak.max(*o);
        }
        self.peak_db = frame_peak
            .max(PEAK_DECAY_DB_PER_S.mul_add(-dt, self.peak_db))
            .max(PEAK_FLOOR_DB);
        let floor = self.peak_db - RANGE_DB;
        for o in out.iter_mut() {
            *o = ((*o - floor) / RANGE_DB).clamp(0.0, 1.0);
        }
    }
}

fn synthetic(t: f32, out: &mut [f32]) {
    let n = f(out.len().max(1));
    let beat = (t * 7.5).sin().max(0.0).powi(3);
    for (i, o) in out.iter_mut().enumerate() {
        let x = f(i) / n;
        let wave = x.mul_add(9.0, t * 2.3).sin() * x.mul_add(-5.0, t * 1.1).sin();
        let shimmer = x.mul_add(23.0, t * 5.7).sin();
        let body = 0.55 * 0.65_f32.mul_add(-x, 1.0);
        let kick = beat * x.mul_add(-3.0, 1.0).max(0.0) * 0.35;
        *o = shimmer
            .mul_add(0.08, wave.mul_add(0.25, 0.3).mul_add(body, kick))
            .clamp(0.0, 1.0);
    }
}

pub struct Visualizer {
    shared: Arc<Shared>,
    analyzer: Analyzer,
    target: Vec<f32>,
    level: Vec<f32>,
    velocity: Vec<f32>,
    started: Instant,
    last: Instant,
}

impl std::fmt::Debug for Visualizer {
    fn fmt(&self, fm: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fm.debug_struct("Visualizer")
            .field("live", &self.is_live())
            .finish_non_exhaustive()
    }
}

impl Visualizer {
    pub fn spawn() -> Self {
        let shared = Arc::new(Shared {
            ring: Mutex::new(Ring {
                buf: [0.0; RING_SIZE],
                pos: 0,
            }),
            live: AtomicBool::new(false),
        });
        let worker = Arc::clone(&shared);
        // Spawn failure is ignored because the synthetic fallback covers it.
        let _spawned = thread::Builder::new()
            .name("viz-capture".into())
            .spawn(move || capture(&worker));
        let now = Instant::now();
        Self {
            shared,
            analyzer: Analyzer::new(),
            target: Vec::new(),
            level: Vec::new(),
            velocity: Vec::new(),
            started: now,
            last: now,
        }
    }

    pub fn is_live(&self) -> bool {
        self.shared.live.load(Ordering::Relaxed)
    }

    pub fn fill(&mut self, out: &mut [f32], playing: bool) {
        let now = Instant::now();
        let dt = now
            .duration_since(self.last)
            .as_secs_f32()
            .clamp(0.001, 0.25);
        self.last = now;
        let n = out.len();
        self.target.resize(n, 0.0);
        self.level.resize(n, 0.0);
        self.velocity.resize(n, 0.0);

        if !playing {
            self.target.fill(0.0);
        } else if self.is_live() {
            self.shared
                .ring
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .latest(&mut self.analyzer.samples);
            self.analyzer.analyze(&mut self.target, dt);
        } else {
            synthetic(
                now.duration_since(self.started).as_secs_f32(),
                &mut self.target,
            );
        }

        for (((o, &t), l), v) in out
            .iter_mut()
            .zip(&self.target)
            .zip(&mut self.level)
            .zip(&mut self.velocity)
        {
            if t >= *l {
                *l = (t - *l).mul_add(ATTACK, *l);
                *v = 0.0;
            } else {
                *v = GRAVITY.mul_add(dt, *v);
                *l = (-*v).mul_add(dt, *l).max(t);
            }
            *o = l.clamp(0.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_targets(n: usize, hz: f32) -> Vec<f32> {
        let mut a = Analyzer::new();
        for (i, s) in a.samples.iter_mut().enumerate() {
            *s = 0.5 * (TAU * hz * f(i) / 44_100.0).sin();
        }
        let mut out = vec![0.0; n];
        a.analyze(&mut out, 1.0 / 30.0);
        out
    }

    #[test]
    fn sine_peaks_in_expected_band() {
        let n = 32;
        let out = sine_targets(n, 1000.0);
        let peak = out
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(usize::MAX, |(i, _)| i);
        let expected = idx(f(n) * (1000.0_f32 / F_MIN).ln() / (F_MAX / F_MIN).ln());
        assert!(
            peak.abs_diff(expected) <= 1,
            "peak {peak}, expected {expected}"
        );
        assert!(
            out.get(peak).is_some_and(|&v| v > 0.99),
            "peak band {peak} too weak"
        );
    }

    #[test]
    fn any_length_is_covered() {
        for n in 1..=128 {
            let out = sine_targets(n, 440.0);
            assert_eq!(out.len(), n);
            assert!(out.iter().all(|v| (0.0..=1.0).contains(v)));
        }
    }
}
