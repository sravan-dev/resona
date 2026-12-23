//! Biquad magnitude maths (RBJ cookbook) used to draw the response curve and
//! to work out how much headroom the clipping guard needs.

use crate::settings::*;

const FS: f64 = 48_000.0;

#[derive(Clone, Copy)]
enum Kind {
    Peaking,
    LowShelf,
    HighShelf,
}

fn coeffs(kind: Kind, f0: f64, q: f64, gain_db: f64) -> [f64; 6] {
    let a = 10f64.powf(gain_db / 40.0);
    let w0 = 2.0 * std::f64::consts::PI * f0 / FS;
    let (sw, cw) = w0.sin_cos();
    let alpha = sw / (2.0 * q);
    match kind {
        Kind::Peaking => [
            1.0 + alpha * a,
            -2.0 * cw,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cw,
            1.0 - alpha / a,
        ],
        Kind::LowShelf => {
            let sa = 2.0 * a.sqrt() * alpha;
            [
                a * ((a + 1.0) - (a - 1.0) * cw + sa),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cw),
                a * ((a + 1.0) - (a - 1.0) * cw - sa),
                (a + 1.0) + (a - 1.0) * cw + sa,
                -2.0 * ((a - 1.0) + (a + 1.0) * cw),
                (a + 1.0) + (a - 1.0) * cw - sa,
            ]
        }
        Kind::HighShelf => {
            let sa = 2.0 * a.sqrt() * alpha;
            [
                a * ((a + 1.0) + (a - 1.0) * cw + sa),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cw),
                a * ((a + 1.0) + (a - 1.0) * cw - sa),
                (a + 1.0) - (a - 1.0) * cw + sa,
                2.0 * ((a - 1.0) - (a + 1.0) * cw),
                (a + 1.0) - (a - 1.0) * cw - sa,
            ]
        }
    }
}

fn mag_db(c: &[f64; 6], f: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * f / FS;
    let (s1, c1) = w.sin_cos();
    let (s2, c2) = (2.0 * w).sin_cos();
    let nr = c[0] + c[1] * c1 + c[2] * c2;
    let ni = -(c[1] * s1 + c[2] * s2);
    let dr = c[3] + c[4] * c1 + c[5] * c2;
    let di = -(c[4] * s1 + c[5] * s2);
    10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).log10()
}

/// Combined gain of the EQ bands and effects at `f` Hz (preamp excluded).
pub fn response_db(s: &Settings, f: f64) -> f64 {
    let mut db = 0.0;
    for (i, &f0) in s.freqs.iter().enumerate() {
        if s.gains[i] != 0.0 {
            db += mag_db(&coeffs(Kind::Peaking, f0, BAND_Q, s.gains[i]), f);
        }
    }
    if s.bass_db() != 0.0 {
        db += mag_db(&coeffs(Kind::LowShelf, BASS_FREQ, SHELF_Q, s.bass_db()), f);
    }
    if s.clarity_db() != 0.0 {
        db += mag_db(&coeffs(Kind::HighShelf, CLARITY_FREQ, SHELF_Q, s.clarity_db()), f);
    }
    db
}

/// Highest point of the curve across the audible range.
pub fn peak_db(s: &Settings) -> f64 {
    let (lo, hi) = (20f64.ln(), 20_000f64.ln());
    (0..=300)
        .map(|i| response_db(s, (lo + (hi - lo) * i as f64 / 300.0).exp()))
        .fold(f64::MIN, f64::max)
}

/// Stereo mixer gains: (direct, inverted opposite channel, delayed opposite).
/// Surround widens the image with mid/side: L' = M + k·S.
pub fn mix_gains(s: &Settings) -> (f64, f64, f64) {
    let k = 1.0 + 0.8 * s.fx.surround;
    ((1.0 + k) / 2.0, (k - 1.0) / 2.0, 0.45 * s.fx.ambience)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_is_zero() {
        let s = Settings::default();
        assert!(peak_db(&s).abs() < 1e-9);
    }

    #[test]
    fn band_peaks_at_its_gain() {
        let mut s = Settings::default();
        s.gains[5] = 6.0;
        assert!((response_db(&s, 1000.0) - 6.0).abs() < 0.05);
        assert!(response_db(&s, 50.0).abs() < 0.3);
    }

    #[test]
    fn clipping_guard_offsets_peak() {
        let mut s = Settings::default();
        s.gains[0] = 6.0;
        s.prevent_clipping = true;
        let eff = s.effective_preamp();
        assert!(eff < -5.0 && eff > -7.0, "{eff}");
    }
}
