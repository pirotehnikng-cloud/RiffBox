use rodio::source::SeekError;
use rodio::{Decoder, Source};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const EQ_FREQS: [f32; 5] = [60.0, 230.0, 910.0, 3600.0, 14000.0];
pub const EQ_LABELS: [&str; 5] = ["60Hz", "230Hz", "910Hz", "3.6k", "14k"];

pub struct EqState {
    pub enabled: AtomicBool,
    /// Gains stored in tenths of dB (e.g. -120..=+120 for -12.0..=+12.0 dB).
    pub gains_tenth_db: [AtomicI32; 5],
}

impl EqState {
    pub fn new(enabled: bool, gains_db: [f32; 5]) -> Arc<Self> {
        Arc::new(Self {
            enabled: AtomicBool::new(enabled),
            gains_tenth_db: [
                AtomicI32::new((gains_db[0] * 10.0).round() as i32),
                AtomicI32::new((gains_db[1] * 10.0).round() as i32),
                AtomicI32::new((gains_db[2] * 10.0).round() as i32),
                AtomicI32::new((gains_db[3] * 10.0).round() as i32),
                AtomicI32::new((gains_db[4] * 10.0).round() as i32),
            ],
        })
    }

    pub fn update(&self, enabled: bool, gains_db: [f32; 5]) {
        self.enabled.store(enabled, Ordering::Relaxed);
        for (slot, db) in self.gains_tenth_db.iter().zip(gains_db.iter()) {
            slot.store(
                (db.clamp(-12.0, 12.0) * 10.0).round() as i32,
                Ordering::Relaxed,
            );
        }
    }

    fn read_gains(&self) -> [i32; 5] {
        [
            self.gains_tenth_db[0].load(Ordering::Relaxed),
            self.gains_tenth_db[1].load(Ordering::Relaxed),
            self.gains_tenth_db[2].load(Ordering::Relaxed),
            self.gains_tenth_db[3].load(Ordering::Relaxed),
            self.gains_tenth_db[4].load(Ordering::Relaxed),
        ]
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
    filters: [Biquad; 5],
    cached_gains: [i32; 5],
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
            for i in 0..5 {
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
            sample = sample.clamp(-1.0, 1.0);
        }
        Some(sample)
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

/// Decodes audio bytes in a background pass to extract normalized waveform peaks and duration.
pub fn compute_waveform_and_duration(bytes: &[u8], bins: usize) -> (Vec<f32>, Option<u32>) {
    let offset = id3v2_offset(bytes);
    let trimmed = bytes[offset..].to_vec();
    let decoded = Decoder::new(Cursor::new(trimmed.clone()))
        .or_else(|_| Decoder::new_mp3(Cursor::new(trimmed)));
    let Ok(decoder) = decoded else {
        return (Vec::new(), None);
    };

    let sample_rate = decoder.sample_rate().max(1) as u64;
    let channels = decoder.channels().max(1) as u64;
    let known_dur = decoder.total_duration().map(|d| d.as_secs() as u32);

    // Collect downsampled frame peaks (take 1 sample per 64 frames to keep memory/CPU tiny).
    let mut raw_peaks = Vec::with_capacity(4096);
    let mut total_samples: u64 = 0;
    let mut block_max: f32 = 0.0;
    let stride = 64 * channels as usize;

    for sample in decoder {
        let amp = (sample as f32 / i16::MAX as f32).abs();
        if amp > block_max {
            block_max = amp;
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
        let secs = total_samples / (sample_rate * channels);
        (secs > 0).then_some(secs as u32)
    });

    if raw_peaks.is_empty() || bins == 0 {
        return (vec![0.08; bins], computed_dur);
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

    (out, computed_dur)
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
