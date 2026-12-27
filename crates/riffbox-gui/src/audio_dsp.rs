use rodio::source::SeekError;
use rodio::{Decoder, Source};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const EQ_BANDS: usize = 10;
pub const EQ_FREQS: [f32; EQ_BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
pub const EQ_LABELS: [&str; EQ_BANDS] = [
    "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
];

pub struct EqState {
    pub enabled: AtomicBool,
    /// Gains stored in tenths of dB (e.g. -120..=+120 for -12.0..=+12.0 dB).
    pub gains_tenth_db: [AtomicI32; EQ_BANDS],
    /// Linear output scale in thousandths (1000 = 1.0x) for ReplayGain & fades.
    pub output_scale_milli: AtomicI32,
}

impl EqState {
    pub fn new(enabled: bool, gains_db: [f32; EQ_BANDS]) -> Arc<Self> {
        Arc::new(Self {
            enabled: AtomicBool::new(enabled),
            gains_tenth_db: std::array::from_fn(|i| {
                AtomicI32::new((gains_db[i] * 10.0).round() as i32)
            }),
            output_scale_milli: AtomicI32::new(1000),
        })
    }

    pub fn set_output_scale(&self, scale: f32) {
        self.output_scale_milli.store(
            (scale.clamp(0.1, 2.0) * 1000.0).round() as i32,
            Ordering::Relaxed,
        );
    }

    pub fn update(&self, enabled: bool, gains_db: [f32; EQ_BANDS]) {
        self.enabled.store(enabled, Ordering::Relaxed);
        for (slot, db) in self.gains_tenth_db.iter().zip(gains_db.iter()) {
            slot.store(
                (db.clamp(-12.0, 12.0) * 10.0).round() as i32,
                Ordering::Relaxed,
            );
        }
    }

    fn read_gains(&self) -> [i32; EQ_BANDS] {
        std::array::from_fn(|i| self.gains_tenth_db[i].load(Ordering::Relaxed))
    }
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; 2],
    z2: [f32; 2],
}

impl Biquad {
    fn peaking(sample_rate: f32, freq: f32, q: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.05 || sample_rate <= 0.0 || freq >= sample_rate * 0.48 {
            return Self {
                b0: 1.0,
                b1: 0.0,
                b2: 0.0,
                a1: 0.0,
                a2: 0.0,
                z1: [0.0; 2],
                z2: [0.0; 2],
            };
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * freq / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha / a;

        Self {
            b0: (1.0 + alpha * a) / a0,
            b1: (-2.0 * cos_w0) / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha / a) / a0,
            z1: [0.0; 2],
            z2: [0.0; 2],
        }
    }

    fn update_coeffs(&mut self, sample_rate: f32, freq: f32, q: f32, gain_db: f32) {
        let next = Self::peaking(sample_rate, freq, q, gain_db);
        self.b0 = next.b0;
        self.b1 = next.b1;
        self.b2 = next.b2;
        self.a1 = next.a1;
        self.a2 = next.a2;
    }

    #[inline]
    fn process(&mut self, ch: usize, x: f32) -> f32 {
        let idx = ch.min(1);
        let y = self.b0 * x + self.z1[idx];
        self.z1[idx] = self.b1 * x - self.a1 * y + self.z2[idx];
        self.z2[idx] = self.b2 * x - self.a2 * y;
        y
    }
}

pub struct EqSource<S> {
    inner: S,
    eq: Arc<EqState>,
    filters: [Biquad; EQ_BANDS],
    cached_gains: [i32; EQ_BANDS],
    sample_idx: usize,
    channels: usize,
    sample_rate: f32,
}

impl<S: Source<Item = f32>> EqSource<S> {
    pub fn new(inner: S, eq: Arc<EqState>) -> Self {
        let channels = inner.channels().max(1) as usize;
        let sample_rate = inner.sample_rate().max(8000) as f32;
        let cached_gains = eq.read_gains();
        let filters = std::array::from_fn(|i| {
            Biquad::peaking(sample_rate, EQ_FREQS[i], 1.4, cached_gains[i] as f32 / 10.0)
        });
        Self {
            inner,
            eq,
            filters,
            cached_gains,
            sample_idx: 0,
            channels,
            sample_rate,
        }
    }

    fn refresh_if_needed(&mut self) {
        let gains = self.eq.read_gains();
        if gains != self.cached_gains {
            for i in 0..EQ_BANDS {
                if gains[i] != self.cached_gains[i] {
                    self.filters[i].update_coeffs(
                        self.sample_rate,
                        EQ_FREQS[i],
                        1.4,
                        gains[i] as f32 / 10.0,
                    );
                }
            }
            self.cached_gains = gains;
        }
    }
}

impl<S: Source<Item = f32>> Iterator for EqSource<S> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let mut sample = self.inner.next()?;
        let ch = self.sample_idx % self.channels;
        self.sample_idx = self.sample_idx.wrapping_add(1);
        if self.sample_idx % 256 == 1 {
            self.refresh_if_needed();
        }
        if self.eq.enabled.load(Ordering::Relaxed) {
            for f in &mut self.filters {
                sample = f.process(ch, sample);
            }
        }
        let scale = self.eq.output_scale_milli.load(Ordering::Relaxed) as f32 / 1000.0;
        Some((sample * scale).clamp(-1.0, 1.0))
    }
}

impl<S: Source<Item = f32>> Source for EqSource<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.inner.channels()
    }

    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.inner.try_seek(pos)
    }
}

pub fn id3v2_offset(bytes: &[u8]) -> usize {
    if bytes.len() >= 10 && &bytes[..3] == b"ID3" {
        let size = ((bytes[6] as usize & 0x7f) << 21)
            | ((bytes[7] as usize & 0x7f) << 14)
            | ((bytes[8] as usize & 0x7f) << 7)
            | (bytes[9] as usize & 0x7f);
        let total = 10 + size;
        if total < bytes.len() {
            return total;
        }
    }
    0
}

pub struct AudioAnalysis {
    pub peaks: Vec<f32>,
    pub spectrum_slices: Vec<[f32; 16]>,
    pub rms_gain: f32,
    pub duration_secs: Option<u32>,
}

/// Decodes audio bytes in a background pass to extract waveform peaks, time-indexed
/// 16-band energy slices, RMS ReplayGain multiplier, and track duration.
pub fn analyze_audio(bytes: &[u8], bins: usize) -> AudioAnalysis {
    let offset = id3v2_offset(bytes);
    let trimmed = bytes[offset..].to_vec();
    let decoded = Decoder::new(Cursor::new(trimmed.clone()))
        .or_else(|_| Decoder::new_mp3(Cursor::new(trimmed)));
    let Ok(decoder) = decoded else {
        return AudioAnalysis {
            peaks: Vec::new(),
            spectrum_slices: Vec::new(),
            rms_gain: 1.0,
            duration_secs: None,
        };
    };

    let sample_rate = decoder.sample_rate().max(1) as f32;
    let channels = decoder.channels().max(1) as usize;
    let known_dur = decoder.total_duration().map(|d| d.as_secs() as u32);

    let mut raw_peaks = Vec::with_capacity(4096);
    let mut mono_window = Vec::with_capacity(512);
    let mut spectrum_slices = Vec::with_capacity(512);
    let mut total_samples: u64 = 0;
    let mut block_max: f32 = 0.0;
    let mut sum_sq: f64 = 0.0;
    let stride = 64 * channels;
    let spec_stride = (sample_rate as usize / 10).max(1024);

    for sample in decoder {
        let f = sample as f32 / i16::MAX as f32;
        let amp = f.abs();
        if amp > block_max {
            block_max = amp;
        }
        sum_sq += (f as f64) * (f as f64);
        if (total_samples as usize).is_multiple_of(channels) {
            mono_window.push(f);
            if mono_window.len() >= 256 && spectrum_slices.len() < 4000 {
                // Only compute a compact Goertzel spectrum slice at ~10 Hz intervals.
                if (total_samples as usize / channels) % (spec_stride / 10).max(256) < 256 {
                    spectrum_slices.push(compute_16_bands(&mono_window, sample_rate));
                }
                mono_window.clear();
            }
        }
        total_samples += 1;
        if (total_samples as usize).is_multiple_of(stride) {
            raw_peaks.push(block_max);
            block_max = 0.0;
        }
    }
    if block_max > 0.0 {
        raw_peaks.push(block_max);
    }

    let computed_dur = known_dur.or_else(|| {
        let secs = total_samples / (sample_rate as u64 * channels as u64);
        (secs > 0).then_some(secs as u32)
    });

    let rms = if total_samples > 0 {
        (sum_sq / total_samples as f64).sqrt() as f32
    } else {
        0.18
    };
    let rms_gain = if rms > 0.01 {
        (0.18 / rms).clamp(0.45, 1.55)
    } else {
        1.0
    };

    if raw_peaks.is_empty() || bins == 0 {
        return AudioAnalysis {
            peaks: vec![0.08; bins],
            spectrum_slices,
            rms_gain,
            duration_secs: computed_dur,
        };
    }

    let mut out = Vec::with_capacity(bins);
    let chunk = (raw_peaks.len() as f32 / bins as f32).max(1.0);
    for i in 0..bins {
        let start = (i as f32 * chunk) as usize;
        let end = (((i + 1) as f32 * chunk) as usize)
            .max(start + 1)
            .min(raw_peaks.len());
        let avg = raw_peaks[start..end].iter().sum::<f32>() / (end - start) as f32;
        out.push(avg.clamp(0.06, 1.0));
    }

    let max_val = out.iter().copied().fold(0.0_f32, f32::max);
    if max_val > 0.01 {
        for v in &mut out {
            *v = (*v / max_val).clamp(0.08, 1.0);
        }
    }

    AudioAnalysis {
        peaks: out,
        spectrum_slices,
        rms_gain,
        duration_secs: computed_dur,
    }
}

fn compute_16_bands(samples: &[f32], sample_rate: f32) -> [f32; 16] {
    const FREQS: [f32; 16] = [
        45.0, 75.0, 115.0, 175.0, 260.0, 390.0, 580.0, 860.0, 1250.0, 1850.0, 2700.0, 4000.0,
        5900.0, 8500.0, 11500.0, 15000.0,
    ];
    let n = samples.len().max(1) as f32;
    let mut bands = [0.08_f32; 16];
    for (idx, &freq) in FREQS.iter().enumerate() {
        if freq >= sample_rate * 0.48 {
            continue;
        }
        let coeff = 2.0 * (2.0 * std::f32::consts::PI * freq / sample_rate).cos();
        let (mut q1, mut q2) = (0.0_f32, 0.0_f32);
        for &s in samples {
            let q0 = coeff * q1 - q2 + s;
            q2 = q1;
            q1 = q0;
        }
        let mag = (q1 * q1 + q2 * q2 - q1 * q2 * coeff).max(0.0).sqrt() / n;
        bands[idx] = (mag * 3.8).clamp(0.06, 1.0);
    }
    bands
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn biquad_unity_passes_signal_unchanged() {
        let mut bq = Biquad::peaking(44100.0, 1000.0, 1.4, 0.0);
        for x in [0.1, -0.5, 0.75, -0.25] {
            let y = bq.process(0, x);
            assert!((y - x).abs() < 1e-6);
        }
    }
}
