use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rodio::source::SeekError;
use rodio::{ChannelCount, Sample, SampleRate, Source};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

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
const TAP_BATCH: usize = 512;

const HANN_COEFF: f32 = 0.5;
const HANN_PEAK_DIVISOR: f32 = 4.0;
const TILT_REFERENCE_HZ: f32 = 1000.0;
const SILENCE_EPSILON: f32 = 1e-9;
const DB_PER_DECADE_AMPLITUDE: f32 = 20.0;
const MIN_FRAME_DT_S: f32 = 0.001;
const MAX_FRAME_DT_S: f32 = 0.25;
const BEAT_RATE: f32 = 7.5;
const BEAT_SHARPNESS: i32 = 3;
const WAVE_FREQ_A: f32 = 9.0;
const WAVE_SPEED_A: f32 = 2.3;
const WAVE_FREQ_B: f32 = 5.0;
const WAVE_SPEED_B: f32 = 1.1;
const WAVE_LEVEL: f32 = 0.25;
const WAVE_BASE: f32 = 0.3;
const SHIMMER_FREQ: f32 = 23.0;
const SHIMMER_SPEED: f32 = 5.7;
const SHIMMER_LEVEL: f32 = 0.08;
const BODY_LEVEL: f32 = 0.55;
const BODY_TILT: f32 = 0.65;
const KICK_FALLOFF: f32 = 3.0;
const KICK_LEVEL: f32 = 0.35;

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

#[derive(Debug)]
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
        for (slot, &sample) in out.iter_mut().zip(older.iter().chain(newer).skip(FFT_SIZE)) {
            *slot = sample;
        }
    }
}

#[derive(Debug)]
struct Shared {
    ring: Mutex<Ring>,
    live: AtomicBool,
}

impl Shared {
    fn ring(&self) -> MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn clear(&self) {
        self.ring().buf.fill(0.0);
    }
}

/// Handle the player uses to feed the visualizer the PCM it plays.
#[derive(Debug, Clone)]
pub struct Tap {
    shared: Arc<Shared>,
}

impl Tap {
    pub fn wrap<S: Source>(&self, source: S) -> Tapped<S> {
        self.shared.clear();
        Tapped {
            channels: source.channels().get(),
            source,
            shared: Arc::clone(&self.shared),
            batch: Vec::with_capacity(TAP_BATCH),
            frame_sum: 0.0,
            frame_fill: 0,
        }
    }

    pub fn stop(&self) {
        self.shared.live.store(false, Ordering::Relaxed);
    }
}

/// Source adapter that mirrors the mono downmix of everything it yields into the visualizer ring.
#[derive(Debug)]
pub struct Tapped<S> {
    source: S,
    shared: Arc<Shared>,
    channels: u16,
    batch: Vec<f32>,
    frame_sum: f32,
    frame_fill: u16,
}

impl<S> Tapped<S> {
    fn flush(&mut self) {
        if self.batch.is_empty() {
            return;
        }
        let mut ring = self.shared.ring();
        for &sample in &self.batch {
            ring.push(sample);
        }
        drop(ring);
        self.batch.clear();
        self.shared.live.store(true, Ordering::Relaxed);
    }
}

impl<S: Source> Iterator for Tapped<S> {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        let Some(sample) = self.source.next() else {
            self.flush();
            return None;
        };
        self.frame_sum += sample;
        self.frame_fill += 1;
        if self.frame_fill >= self.channels {
            self.batch.push(self.frame_sum / f32::from(self.channels));
            self.frame_sum = 0.0;
            self.frame_fill = 0;
            if self.batch.len() >= TAP_BATCH {
                self.flush();
            }
        }
        Some(sample)
    }
}

impl<S: Source> Source for Tapped<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.source.current_span_len()
    }

    fn channels(&self) -> ChannelCount {
        self.source.channels()
    }

    fn sample_rate(&self) -> SampleRate {
        self.source.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.source.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.source.try_seek(pos)?;
        self.batch.clear();
        self.shared.clear();
        Ok(())
    }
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
            .map(|i| HANN_COEFF * (1.0 - (TAU * f(i) / f(FFT_SIZE - 1)).cos()))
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

    fn layout(&mut self, count: usize) {
        let ratio = F_MAX / F_MIN;
        let edge = |k: usize| F_MIN * ratio.powf(f(k) / f(count));
        self.bands.clear();
        self.bands.extend((0..count).map(|band| {
            let (lo, hi) = (edge(band), edge(band + 1));
            Band {
                lo: lo / BIN_HZ,
                hi: hi / BIN_HZ,
                tilt_db: TILT_DB_PER_OCTAVE * ((lo * hi).sqrt() / TILT_REFERENCE_HZ).log2(),
            }
        }));
    }

    fn analyze(&mut self, out: &mut [f32], dt: f32) {
        if self.bands.len() != out.len() {
            self.layout(out.len());
        }
        for ((cell, &weight), &sample) in self
            .buf
            .iter_mut()
            .zip(&self.window)
            .zip(self.samples.iter())
        {
            *cell = Complex::new(sample * weight, 0.0);
        }
        self.fft
            .process_with_scratch(&mut self.buf, &mut self.scratch);

        // A full-scale sine under a Hann window peaks at FFT_SIZE / 4, so scale by its inverse.
        let norm = HANN_PEAK_DIVISOR / f(FFT_SIZE);
        let last = FFT_SIZE / 2 - 1;
        let mag = |i: usize| self.buf.get(i.min(last)).map_or(0.0, |c| c.norm() * norm);
        let mut frame_peak = f32::MIN;
        for (slot, band) in out.iter_mut().zip(&self.bands) {
            let magnitude = if band.hi - band.lo < 1.0 {
                let centre = (band.lo * band.hi).sqrt();
                let i = idx(centre);
                let frac = centre - f(i);
                mag(i).mul_add(1.0 - frac, mag(i + 1) * frac)
            } else {
                (idx(band.lo.ceil())..=idx(band.hi))
                    .map(mag)
                    .fold(0.0, f32::max)
            };
            *slot = DB_PER_DECADE_AMPLITUDE
                .mul_add((magnitude + SILENCE_EPSILON).log10(), band.tilt_db);
            frame_peak = frame_peak.max(*slot);
        }
        self.peak_db = frame_peak
            .max(PEAK_DECAY_DB_PER_S.mul_add(-dt, self.peak_db))
            .max(PEAK_FLOOR_DB);
        let floor = self.peak_db - RANGE_DB;
        for slot in out.iter_mut() {
            *slot = ((*slot - floor) / RANGE_DB).clamp(0.0, 1.0);
        }
    }
}

fn synthetic(time: f32, out: &mut [f32]) {
    let len = f(out.len().max(1));
    let beat = (time * BEAT_RATE).sin().max(0.0).powi(BEAT_SHARPNESS);
    for (i, slot) in out.iter_mut().enumerate() {
        let x = f(i) / len;
        let wave = x.mul_add(WAVE_FREQ_A, time * WAVE_SPEED_A).sin()
            * x.mul_add(-WAVE_FREQ_B, time * WAVE_SPEED_B).sin();
        let shimmer = x.mul_add(SHIMMER_FREQ, time * SHIMMER_SPEED).sin();
        let body = BODY_LEVEL * BODY_TILT.mul_add(-x, 1.0);
        let kick = beat * x.mul_add(-KICK_FALLOFF, 1.0).max(0.0) * KICK_LEVEL;
        *slot = shimmer
            .mul_add(
                SHIMMER_LEVEL,
                wave.mul_add(WAVE_LEVEL, WAVE_BASE).mul_add(body, kick),
            )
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
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            ring: Mutex::new(Ring {
                buf: [0.0; RING_SIZE],
                pos: 0,
            }),
            live: AtomicBool::new(false),
        });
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

    pub fn tap(&self) -> Tap {
        Tap {
            shared: Arc::clone(&self.shared),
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
            .clamp(MIN_FRAME_DT_S, MAX_FRAME_DT_S);
        self.last = now;
        let len = out.len();
        self.target.resize(len, 0.0);
        self.level.resize(len, 0.0);
        self.velocity.resize(len, 0.0);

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

        for (((slot, &goal), level), velocity) in out
            .iter_mut()
            .zip(&self.target)
            .zip(&mut self.level)
            .zip(&mut self.velocity)
        {
            if goal >= *level {
                *level = (goal - *level).mul_add(ATTACK, *level);
                *velocity = 0.0;
            } else {
                *velocity = GRAVITY.mul_add(dt, *velocity);
                *level = (-*velocity).mul_add(dt, *level).max(goal);
            }
            *slot = level.clamp(0.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_targets(bands: usize, hz: f32) -> Vec<f32> {
        let mut analyzer = Analyzer::new();
        for (i, sample) in analyzer.samples.iter_mut().enumerate() {
            *sample = 0.5 * (TAU * hz * f(i) / 44_100.0).sin();
        }
        let mut out = vec![0.0; bands];
        analyzer.analyze(&mut out, 1.0 / 30.0);
        out
    }

    #[test]
    fn sine_peaks_in_expected_band() {
        let bands = 32;
        let out = sine_targets(bands, 1000.0);
        let peak = out
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(usize::MAX, |(i, _)| i);
        let expected = idx(f(bands) * (1000.0_f32 / F_MIN).ln() / (F_MAX / F_MIN).ln());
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
    fn tap_mirrors_the_mono_downmix_and_goes_live() {
        let viz = Visualizer::new();
        let (two, rate) = (
            ChannelCount::MIN.saturating_add(1),
            SampleRate::MIN.saturating_add(44_099),
        );
        let stereo: Vec<f32> = [1.0, 0.0].repeat(10);
        let mut tapped = viz
            .tap()
            .wrap(rodio::buffer::SamplesBuffer::new(two, rate, stereo));
        assert!(!viz.is_live());
        assert_eq!(tapped.by_ref().count(), 20);
        assert!(viz.is_live());
        let mut out = [0.0; FFT_SIZE];
        viz.shared.ring().latest(&mut out);
        assert!(
            out.iter()
                .rev()
                .take(10)
                .all(|&s| (s - 0.5).abs() < f32::EPSILON)
        );
    }

    #[test]
    fn any_length_is_covered() {
        for bands in 1..=128 {
            let out = sine_targets(bands, 440.0);
            assert_eq!(out.len(), bands);
            assert!(out.iter().all(|v| (0.0..=1.0).contains(v)));
        }
    }
}
