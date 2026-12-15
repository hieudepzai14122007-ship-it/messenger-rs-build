//! Sample rate conversion: a streaming windowed-sinc resampler for mono audio.
//!
//! Good enough for speech and casual music (about 90 dB stop band), cheap enough to
//! run on the microphone stream in real time, and exact in length: `n` input
//! samples always come out as `round(n * out / in)` samples once flushed.

use std::f64::consts::PI;
use std::sync::OnceLock;

/// Zero crossings of the sinc kernel on each side.
const HALF_TAPS: usize = 16;
/// Kernel table resolution (entries per unit of the normalised kernel).
const PHASES: usize = 512;

/// The normalised kernel `sinc(u) * blackman(u / HALF_TAPS)` for `u` in
/// `[-HALF_TAPS, HALF_TAPS]`, sampled every `1 / PHASES`.
fn kernel() -> &'static [f32] {
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let n = HALF_TAPS * PHASES;
        (0..=2 * n)
            .map(|i| {
                let u = (i as f64 - n as f64) / PHASES as f64;
                let sinc = if u == 0.0 {
                    1.0
                } else {
                    (PI * u).sin() / (PI * u)
                };
                // Blackman window over [-HALF_TAPS, HALF_TAPS].
                let x = (u / HALF_TAPS as f64 + 1.0) / 2.0;
                let w = 0.42 - 0.5 * (2.0 * PI * x).cos() + 0.08 * (4.0 * PI * x).cos();
                (sinc * w) as f32
            })
            .collect()
    })
}

/// `kernel()` at `u`, linearly interpolated; zero outside the window.
fn g(u: f64) -> f32 {
    let t = kernel();
    let x = (u + HALF_TAPS as f64) * PHASES as f64;
    if x <= 0.0 || x >= (t.len() - 1) as f64 {
        return 0.0;
    }
    let i = x as usize;
    let f = (x - i as f64) as f32;
    t[i] + (t[i + 1] - t[i]) * f
}

pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    /// Low-pass cutoff relative to the input Nyquist frequency (1 when upsampling).
    cutoff: f64,
    /// How far the kernel reaches, in input samples, on each side.
    reach: usize,
    /// Input samples still needed; `buf[0]` is input sample number `base`.
    buf: Vec<f32>,
    base: u64,
    /// Input samples received in total.
    received: u64,
    /// Output samples produced in total.
    produced: u64,
    passthrough: bool,
}

impl Resampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        let (in_rate, out_rate) = (in_rate.max(1), out_rate.max(1));
        let step = in_rate as f64 / out_rate as f64;
        let cutoff = (out_rate as f64 / in_rate as f64).min(1.0);
        Self {
            step,
            // A little below Nyquist so the transition band does not alias.
            cutoff: cutoff * 0.94,
            reach: (HALF_TAPS as f64 / (cutoff * 0.94)).ceil() as usize + 1,
            buf: Vec::new(),
            base: 0,
            received: 0,
            produced: 0,
            passthrough: in_rate == out_rate,
        }
    }

    /// Feed input; appends whatever output is ready to `out`.
    /// Start over with a new stream, keeping the allocated buffer.
    pub fn reset(&mut self) {
        self.buf.clear();
        self.base = 0;
        self.received = 0;
        self.produced = 0;
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.passthrough {
            out.extend_from_slice(input);
            self.received += input.len() as u64;
            self.produced = self.received;
            return;
        }
        self.buf.extend_from_slice(input);
        self.received += input.len() as u64;
        self.run(self.received, out);
    }

    /// End of input: produce the remaining output.
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        if self.passthrough {
            return;
        }
        let total = (self.received as f64 / self.step).round() as u64;
        // Silence after the end, so the last outputs see a whole kernel.
        let pad = self.reach * 2 + 2;
        self.buf.extend(std::iter::repeat_n(0.0, pad));
        let available = self.received + pad as u64;
        while self.produced < total {
            let before = self.produced;
            self.run(available, out);
            if self.produced == before {
                break;
            }
        }
        out.truncate(out.len() - (self.produced.saturating_sub(total)) as usize);
        self.produced = self.produced.min(total);
    }

    /// Produce outputs whose kernel fits in the first `available` input samples.
    fn run(&mut self, available: u64, out: &mut Vec<f32>) {
        let reach = self.reach as i64;
        loop {
            let t = self.produced as f64 * self.step;
            let center = t.floor() as i64;
            if center + reach >= available as i64 {
                break;
            }
            let mut acc = 0.0f32;
            for k in (center - reach + 1)..=(center + reach) {
                if k < 0 {
                    continue;
                }
                let x = self.buf[(k as u64 - self.base) as usize];
                if x != 0.0 {
                    acc += x * g(self.cutoff * (t - k as f64));
                }
            }
            out.push(acc * self.cutoff as f32);
            self.produced += 1;
        }
        // Drop input no future output can reach.
        let next = (self.produced as f64 * self.step).floor() as i64 - reach;
        if next > self.base as i64 {
            let drop = ((next as u64 - self.base) as usize).min(self.buf.len());
            self.buf.drain(..drop);
            self.base += drop as u64;
        }
    }
}

#[cfg(test)]
/// Resample a whole clip at once.
pub fn resample(input: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
    let mut r = Resampler::new(in_rate, out_rate);
    let mut out =
        Vec::with_capacity((input.len() as f64 * out_rate as f64 / in_rate as f64) as usize + 8);
    r.process(input, &mut out);
    r.flush(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64, rate: u32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * PI * freq * i as f64 / rate as f64).sin() as f32 * 0.5)
            .collect()
    }

    /// Signal-to-error ratio in dB, ignoring `edge` samples at both ends.
    fn snr(got: &[f32], want: &[f32], edge: usize) -> f64 {
        let (mut sig, mut err) = (0.0f64, 0.0f64);
        for i in edge..want.len().min(got.len()) - edge {
            sig += (want[i] as f64).powi(2);
            err += (got[i] as f64 - want[i] as f64).powi(2);
        }
        10.0 * (sig / err.max(1e-20)).log10()
    }

    #[test]
    fn upsampling_keeps_a_tone_and_the_length() {
        let input = sine(1000.0, 16_000, 16_000);
        let out = resample(&input, 16_000, 48_000);
        assert_eq!(out.len(), 48_000);
        let want = sine(1000.0, 48_000, 48_000);
        let s = snr(&out, &want, 200);
        assert!(s > 60.0, "snr {s:.1} dB");
    }

    #[test]
    fn odd_ratio_keeps_a_tone() {
        let input = sine(440.0, 44_100, 44_100);
        let out = resample(&input, 44_100, 48_000);
        assert_eq!(out.len(), 48_000);
        let s = snr(&out, &sine(440.0, 48_000, 48_000), 200);
        assert!(s > 60.0, "snr {s:.1} dB");
    }

    #[test]
    fn downsampling_removes_what_cannot_be_represented() {
        // 10 kHz does not fit in 16 kHz audio: it must vanish, not alias to 6 kHz.
        let input = sine(10_000.0, 48_000, 48_000);
        let out = resample(&input, 48_000, 16_000);
        assert_eq!(out.len(), 16_000);
        let rms = (out[200..15_800].iter().map(|x| x * x).sum::<f32>() / 15_600.0).sqrt();
        assert!(rms < 0.5 * 0.707 * 0.001, "leaked rms {rms}");
        // While 3 kHz passes untouched.
        let out = resample(&sine(3000.0, 48_000, 48_000), 48_000, 16_000);
        let s = snr(&out, &sine(3000.0, 16_000, 16_000), 100);
        assert!(s > 50.0, "snr {s:.1} dB");
    }

    #[test]
    fn streaming_in_odd_chunks_matches_one_shot() {
        let input = sine(700.0, 44_100, 30_001);
        let whole = resample(&input, 44_100, 48_000);
        let mut r = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        for chunk in input.chunks(333) {
            r.process(chunk, &mut out);
        }
        r.flush(&mut out);
        assert_eq!(out.len(), whole.len());
        for (a, b) in out.iter().zip(&whole) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn same_rate_is_a_copy_and_empty_is_empty() {
        let input = sine(100.0, 48_000, 1000);
        assert_eq!(resample(&input, 48_000, 48_000), input);
        assert!(resample(&[], 16_000, 48_000).is_empty());
    }
}
