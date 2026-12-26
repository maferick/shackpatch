//! Streaming mono resampler with a continuously variable ratio.
//!
//! Windowed-sinc interpolation from a precomputed polyphase table, with linear interpolation
//! between neighbouring phases. The read position is kept as a fraction that never resets, so
//! changing the ratio changes speed without a phase jump.

const PHASES: usize = 512;
const BASE_TAPS: usize = 48;
const KAISER_BETA: f64 = 9.0;

pub struct Resampler {
    taps: usize,
    /// `(PHASES + 1) * taps` coefficients; the extra row lets the last phase interpolate.
    table: Vec<f32>,
    /// Last `taps` inputs, stored twice so any window is one contiguous slice.
    history: Vec<f32>,
    head: usize,
    frac: f64,
    base_step: f64,
    step: f64,
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1e-14 {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

impl Resampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        let base_step = in_rate as f64 / out_rate as f64;
        // When reducing the rate, lower the cutoff and lengthen the filter to match.
        let squeeze = base_step.max(1.0);
        let taps = (BASE_TAPS as f64 * squeeze / 2.0).ceil() as usize * 2;
        // Cutoff at 0.88 of Nyquist puts the stop band edge at about Nyquist (21.1 / 24 kHz).
        let cutoff = 0.88 / squeeze;
        let half = taps as f64 / 2.0;
        let mut table = vec![0f32; (PHASES + 1) * taps];
        for (p, row) in table.chunks_exact_mut(taps).enumerate() {
            let frac = p as f64 / PHASES as f64;
            let mut coeffs: Vec<f64> = (0..taps)
                .map(|t| {
                    // Distance from this tap to the interpolated point.
                    let x = t as f64 - (half - 1.0) - frac;
                    let w = 1.0 - (x / half).powi(2);
                    if w <= 0.0 {
                        return 0.0;
                    }
                    let window = bessel_i0(KAISER_BETA * w.sqrt()) / bessel_i0(KAISER_BETA);
                    let a = std::f64::consts::PI * x * cutoff;
                    let sinc = if a.abs() < 1e-9 { 1.0 } else { a.sin() / a };
                    cutoff * sinc * window
                })
                .collect();
            let sum: f64 = coeffs.iter().sum();
            coeffs.iter_mut().for_each(|c| *c /= sum);
            for (dst, c) in row.iter_mut().zip(coeffs) {
                *dst = c as f32;
            }
        }
        Resampler {
            taps,
            table,
            history: vec![0.0; taps * 2],
            head: 0,
            frac: 0.0,
            base_step,
            step: base_step,
        }
    }

    /// Consume input faster (positive) or slower (negative) than nominal.
    pub fn set_correction_ppm(&mut self, ppm: f64) {
        self.step = self.base_step * (1.0 + ppm * 1e-6);
    }

    /// Input samples that the next call to `next` will pull.
    pub fn needed(&self) -> usize {
        (self.frac + self.step) as usize
    }

    /// Produces one output sample, pulling `needed()` input samples from `input`.
    pub fn next(&mut self, mut input: impl FnMut() -> f32) -> f32 {
        self.frac += self.step;
        while self.frac >= 1.0 {
            self.frac -= 1.0;
            let s = input();
            self.history[self.head] = s;
            self.history[self.head + self.taps] = s;
            self.head = (self.head + 1) % self.taps;
        }
        let window = &self.history[self.head..self.head + self.taps];
        let phase = self.frac * PHASES as f64;
        let row = (phase as usize).min(PHASES - 1);
        let mix = (phase - row as f64) as f32;
        let (a, b) = self.table[row * self.taps..(row + 2) * self.taps].split_at(self.taps);
        let mut acc = 0.0f32;
        for ((x, a), b) in window.iter().zip(a).zip(b) {
            acc += x * (a + (b - a) * mix);
        }
        acc
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn run(in_rate: u32, out_rate: u32, ppm: f64, hz: f64, n: usize) -> Vec<f64> {
        let mut r = Resampler::new(in_rate, out_rate);
        r.set_correction_ppm(ppm);
        let mut i = 0u64;
        (0..n)
            .map(|_| {
                r.next(|| {
                    let s = (TAU * hz * i as f64 / in_rate as f64).sin() * 0.5;
                    i += 1;
                    s as f32
                }) as f64
            })
            .collect()
    }

    /// Least-squares sine fit at a known frequency: (amplitude, residual/signal in dB).
    fn fit(x: &[f64], hz: f64, rate: f64) -> (f64, f64) {
        let (mut ss, mut cc, mut sc, mut xs, mut xc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let (s, c) = (TAU * hz * i as f64 / rate).sin_cos();
            ss += s * s;
            cc += c * c;
            sc += s * c;
            xs += v * s;
            xc += v * c;
        }
        let det = ss * cc - sc * sc;
        let (a, b) = ((xs * cc - xc * sc) / det, (xc * ss - xs * sc) / det);
        let mut res = 0.0;
        for (i, v) in x.iter().enumerate() {
            let (s, c) = (TAU * hz * i as f64 / rate).sin_cos();
            res += (v - a * s - b * c).powi(2);
        }
        let amp = a.hypot(b);
        (amp, 10.0 * (res / x.len() as f64 / (amp * amp / 2.0)).log10())
    }

    #[test]
    fn tones_stay_clean_at_common_rates() {
        for (i, o) in [(48000, 48000), (44100, 48000), (48000, 44100), (96000, 48000), (48000, 96000), (16000, 48000), (48000, 16000)] {
            for hz in [300.0, 1000.0, 3000.0] {
                let y = run(i, o, 0.0, hz, 24000);
                let (amp, noise) = fit(&y[2000..], hz, o as f64);
                assert!((amp - 0.5).abs() < 0.001, "{i}->{o} {hz} Hz amp {amp}");
                assert!(noise < -90.0, "{i}->{o} {hz} Hz residual {noise:.1} dB");
            }
        }
    }

    #[test]
    fn wide_band_is_flat_to_18k() {
        let y = run(48000, 48000, 100.0, 18000.0, 48000);
        let (amp, noise) = fit(&y[2000..], 18000.0 * 1.0001, 48000.0);
        assert!((amp - 0.5).abs() < 0.01 && noise < -80.0, "{amp} {noise}");
    }

    #[test]
    fn downsampling_rejects_aliases() {
        let y = run(48000, 16000, 0.0, 9500.0, 16000);
        let peak = y[1000..].iter().fold(0f64, |m, v| m.max(v.abs()));
        assert!(peak < 0.5e-3, "alias peak {peak}");
    }

    #[test]
    fn correction_changes_speed_by_exactly_that_much() {
        let mut r = Resampler::new(48000, 48000);
        r.set_correction_ppm(250.0);
        let mut pulled = 0u64;
        for _ in 0..4_800_000 {
            assert!(r.needed() <= 2);
            r.next(|| { pulled += 1; 0.0 });
        }
        assert!((pulled as i64 - 4_801_200).abs() <= 1, "{pulled}");
    }

    #[test]
    fn needed_matches_what_is_pulled() {
        let mut r = Resampler::new(44100, 48000);
        for _ in 0..10_000 {
            let (want, mut got) = (r.needed(), 0);
            r.next(|| { got += 1; 0.0 });
            assert_eq!(want, got);
        }
    }

    #[test]
    fn changing_ratio_does_not_click() {
        let mut r = Resampler::new(48000, 48000);
        let mut i = 0u64;
        let mut prev = 0.0f32;
        for n in 0..96_000 {
            r.set_correction_ppm(if (n / 480) % 2 == 0 { 300.0 } else { -300.0 });
            let y = r.next(|| { i += 1; (TAU * 1000.0 * i as f64 / 48000.0).sin() as f32 * 0.5 });
            // Steepest slope of this tone is 0.0654 per sample. Skip the filter filling up.
            assert!(n < 100 || (y - prev).abs() < 0.0660, "step at {n}");
            prev = y;
        }
    }
}
