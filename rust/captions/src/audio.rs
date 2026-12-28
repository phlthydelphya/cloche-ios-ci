//! Decoded call audio (any rate, interleaved i16) to the recogniser's 16 kHz mono f32.

use crate::RATE;
use zeroize::Zeroize;

const TAPS: usize = 63;
/// The low-pass edge, below the 8 kHz Nyquist of the output, so nothing folds back.
const CUTOFF_HZ: f64 = 7_200.0;

/// A streaming downsampler: keeps just enough of the last chunk (the filter's history and one
/// sample) to join chunks without a seam. Wiped on drop.
pub struct Downsampler {
    rate: u32,
    taps: Vec<f32>,
    hist: Vec<f32>,
    /// Where the next output sample falls, in input samples from the start of the next chunk
    /// (may be -1..0: between the last chunk's final sample and this chunk's first).
    pos: f64,
    step: f64,
    carry: f32,
}

impl Downsampler {
    /// For input at `rate` Hz (8 kHz and up).
    pub fn new(rate: u32) -> Self {
        let rate = rate.max(8_000);
        let taps = if rate > RATE {
            low_pass(rate)
        } else {
            vec![1.0]
        };
        let hist = vec![0.0; taps.len() - 1];
        Self {
            rate,
            taps,
            hist,
            pos: 0.0,
            step: f64::from(rate) / f64::from(RATE),
            carry: 0.0,
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Appends `pcm` (interleaved, `channels` per frame), mixed to mono and resampled to 16 kHz,
    /// to `out`.
    pub fn push(&mut self, pcm: &[i16], channels: usize, out: &mut Vec<f32>) {
        let channels = channels.max(1);
        let frames = pcm.len() / channels;
        if frames == 0 {
            return;
        }
        let mut mono: Vec<f32> = pcm
            .chunks_exact(channels)
            .map(|f| f.iter().map(|&s| f32::from(s)).sum::<f32>() / (32768.0 * channels as f32))
            .collect();

        // Filter: history then this chunk.
        let n_hist = self.hist.len();
        let mut joined = Vec::with_capacity(n_hist + mono.len());
        joined.extend_from_slice(&self.hist);
        joined.extend_from_slice(&mono);
        let mut filtered = Vec::with_capacity(mono.len());
        for i in 0..mono.len() {
            let window = &joined[i..i + self.taps.len()];
            filtered.push(window.iter().zip(&self.taps).map(|(a, b)| a * b).sum());
        }
        self.hist.copy_from_slice(&joined[joined.len() - n_hist..]);
        joined.zeroize();
        mono.zeroize();

        // Resample by linear interpolation between filtered samples.
        let len = filtered.len() as f64;
        let mut t = self.pos;
        while t < len - 1.0 {
            let i = t.floor();
            let frac = (t - i) as f32;
            let (s0, s1) = if i < 0.0 {
                (self.carry, filtered[0])
            } else {
                let i = i as usize;
                (filtered[i], filtered[i + 1])
            };
            out.push(s0 + (s1 - s0) * frac);
            t += self.step;
        }
        self.pos = t - len;
        self.carry = *filtered.last().unwrap_or(&0.0);
        filtered.zeroize();
    }
}

impl Drop for Downsampler {
    fn drop(&mut self) {
        self.hist.zeroize();
        self.carry = 0.0;
    }
}

/// A Hann-windowed sinc low-pass for input at `rate` Hz, unity gain at DC.
fn low_pass(rate: u32) -> Vec<f32> {
    let fc = CUTOFF_HZ / f64::from(rate);
    let mid = (TAPS - 1) as f64 / 2.0;
    let mut taps: Vec<f64> = (0..TAPS)
        .map(|n| {
            let x = n as f64 - mid;
            let sinc = if x == 0.0 {
                2.0 * fc
            } else {
                (2.0 * std::f64::consts::PI * fc * x).sin() / (std::f64::consts::PI * x)
            };
            let hann =
                0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / (TAPS - 1) as f64).cos();
            sinc * hann
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= sum);
    taps.into_iter().map(|t| t as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f64, secs: f64, channels: usize) -> Vec<i16> {
        let n = (f64::from(rate) * secs) as usize;
        let mut v = Vec::with_capacity(n * channels);
        for i in 0..n {
            let s = (2.0 * std::f64::consts::PI * hz * i as f64 / f64::from(rate)).sin();
            let s = (s * 16000.0) as i16;
            for _ in 0..channels {
                v.push(s);
            }
        }
        v
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn crossings(x: &[f32]) -> usize {
        x.windows(2)
            .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
            .count()
    }

    #[test]
    fn keeps_speech_band_tone_in_10ms_chunks() {
        let pcm = tone(48_000, 1_000.0, 1.0, 2);
        let mut d = Downsampler::new(48_000);
        let mut out = Vec::new();
        for chunk in pcm.chunks(480 * 2) {
            d.push(chunk, 2, &mut out);
        }
        assert!((out.len() as i64 - 16_000).abs() <= 2, "len {}", out.len());
        // 1 kHz over one second: about 2000 zero crossings.
        let c = crossings(&out[200..]) as f64 / ((out.len() - 200) as f64 / 16_000.0);
        assert!((c - 2000.0).abs() < 20.0, "crossings/s {c}");
        let level = rms(&out[200..]);
        assert!((level - 0.345).abs() < 0.03, "rms {level}");
    }

    #[test]
    fn blocks_tones_above_8khz() {
        let pcm = tone(48_000, 12_000.0, 0.5, 1);
        let mut d = Downsampler::new(48_000);
        let mut out = Vec::new();
        d.push(&pcm, 1, &mut out);
        assert!(rms(&out[100..]) < 0.02, "rms {}", rms(&out[100..]));
    }

    #[test]
    fn odd_rates_and_passthrough() {
        let pcm = tone(44_100, 500.0, 1.0, 1);
        let mut d = Downsampler::new(44_100);
        let mut out = Vec::new();
        for chunk in pcm.chunks(441) {
            d.push(chunk, 1, &mut out);
        }
        assert!((out.len() as i64 - 16_000).abs() <= 2, "len {}", out.len());
        let pcm = tone(16_000, 500.0, 0.5, 1);
        let mut d = Downsampler::new(16_000);
        let mut out = Vec::new();
        d.push(&pcm, 1, &mut out);
        assert!((out.len() as i64 - 8_000).abs() <= 1);
    }
}
