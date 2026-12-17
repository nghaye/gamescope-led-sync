//! Color math: light settings, correction and its fit (SPEC §4).

use {
    crate::config::Light,
    serde::{Deserialize, Serialize},
};

/// Red, green, blue from 0 to 255.
pub type Rgb = [f32; 3];

/// Compensates for the strip's own color response:
/// `out[c] = clamp(sum(matrix[c][k] * in[k])) ^ gamma[c]`, from 0 to 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Correction {
    pub enabled: bool,
    /// When the calibration was saved, in seconds since 1970.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_at: Option<u64>,
    pub matrix: [[f64; 3]; 3],
    pub gamma: [f64; 3],
}

const IDENTITY: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

impl Default for Correction {
    fn default() -> Self {
        Correction {
            enabled: false,
            saved_at: None,
            matrix: IDENTITY,
            gamma: [1.0; 3],
        }
    }
}

impl Correction {
    pub fn is_identity(&self) -> bool {
        self.matrix == IDENTITY && self.gamma == [1.0; 3]
    }

    /// Apply the correction, whether it is enabled or not.
    pub fn apply(&self, c: Rgb) -> Rgb {
        std::array::from_fn(|row| {
            let mixed: f64 = (0..3)
                .map(|k| self.matrix[row][k] * c[k] as f64 / 255.0)
                .sum();
            (mixed.clamp(0.0, 1.0).powf(self.gamma[row]) * 255.0) as f32
        })
    }
}

/// Saturation, gamma, correction, brightness.
pub fn grade(c: Rgb, light: &Light, correction: &Correction) -> [u8; 3] {
    let saturation = light.saturation as f32;
    let gamma = light.gamma as f32;
    let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let mut out = c.map(|v| {
        let v = (luma + (v - luma) * saturation).clamp(0.0, 255.0);
        255.0 * (v / 255.0).powf(gamma)
    });
    if correction.enabled {
        out = correction.apply(out);
    }
    to_u8(out.map(|v| v * light.brightness as f32))
}

pub fn to_u8(c: Rgb) -> [u8; 3] {
    c.map(|v| v.round().clamp(0.0, 255.0) as u8)
}

/// One calibrated color, from 0 to 1: what the capture measured, and what the
/// strip needed to match it.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub reference: [f64; 3],
    pub adjusted: [f64; 3],
}

/// Fit the correction. Each output channel is independent: for every candidate
/// gamma, the matrix row is a linear least squares problem; keep the best.
pub fn fit(samples: &[Sample]) -> Correction {
    // Pull toward the identity, worth a fraction of one sample: it decides
    // only what the samples leave open.
    const RIDGE: f64 = 0.02;

    let mut correction = Correction {
        enabled: true,
        ..Correction::default()
    };
    for c in 0..3 {
        let mut best = f64::INFINITY;
        for g in 40..=250 {
            let gamma = g as f64 / 100.0;
            // Normal equations of the ridge regression.
            let mut a = [[0.0; 3]; 3];
            let mut b = [0.0; 3];
            for i in 0..3 {
                a[i][i] = RIDGE;
                b[i] = RIDGE * IDENTITY[c][i];
            }
            for s in samples {
                let target = s.adjusted[c].powf(1.0 / gamma);
                for i in 0..3 {
                    b[i] += s.reference[i] * target;
                    for j in 0..3 {
                        a[i][j] += s.reference[i] * s.reference[j];
                    }
                }
            }
            let Some(row) = solve(a, b) else {
                continue;
            };
            let error: f64 = samples
                .iter()
                .map(|s| {
                    let mixed: f64 = (0..3).map(|k| row[k] * s.reference[k]).sum();
                    (mixed.clamp(0.0, 1.0).powf(gamma) - s.adjusted[c]).powi(2)
                })
                .sum::<f64>()
                + RIDGE * gamma.ln().powi(2);
            if error < best {
                best = error;
                correction.matrix[c] = row.map(round4);
                correction.gamma[c] = gamma;
            }
        }
    }
    correction
}

fn round4(v: f64) -> f64 {
    (v.clamp(-4.0, 4.0) * 1e4).round() / 1e4
}

/// Cramer's rule.
fn solve(a: [[f64; 3]; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    let det = |m: &[[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(&a);
    (d.abs() > 1e-12).then(|| {
        std::array::from_fn(|column| {
            let mut m = a;
            for row in 0..3 {
                m[row][column] = b[row];
            }
            det(&m) / d
        })
    })
}

#[cfg(test)]
mod tests {
    use {super::*, crate::calibration::PALETTE};

    fn light() -> Light {
        Light::default()
    }

    #[test]
    fn default_settings_change_nothing() {
        let off = Correction::default();
        assert!(off.is_identity());
        for c in [[0.0, 0.0, 0.0], [12.0, 130.0, 255.0], [255.0; 3]] {
            assert_eq!(grade(c, &light(), &off), to_u8(c));
            assert_eq!(to_u8(off.apply(c)), to_u8(c));
        }
    }

    #[test]
    fn each_setting_goes_the_documented_way() {
        let off = Correction::default();
        let c = [200.0, 100.0, 50.0];
        let with = |change: fn(&mut Light)| {
            let mut l = light();
            change(&mut l);
            grade(c, &l, &off)
        };
        assert_eq!(with(|l| l.brightness = 0.5), [100, 50, 25]);
        let grey = with(|l| l.saturation = 0.0);
        assert!(grey[0] == grey[1] && grey[1] == grey[2], "{grey:?}");
        assert!(with(|l| l.saturation = 2.0)[2] < 50);
        assert!(
            with(|l| l.gamma = 2.0)[1] < 100,
            "above 1 darkens the midtones"
        );
    }

    #[test]
    fn correction_applies_only_when_enabled_and_before_brightness() {
        let mut correction = Correction {
            matrix: [[0.5, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            ..Correction::default()
        };
        let mut l = light();
        l.brightness = 0.5;
        assert_eq!(grade([200.0; 3], &l, &correction), [100, 100, 100]);
        correction.enabled = true;
        assert_eq!(grade([200.0; 3], &l, &correction), [50, 100, 100]);
    }

    fn samples(distort: impl Fn([f64; 3]) -> [f64; 3]) -> Vec<Sample> {
        PALETTE
            .iter()
            .map(|(_, rgb)| {
                let reference = rgb.map(|v| v as f64 / 255.0);
                Sample {
                    reference,
                    adjusted: distort(reference),
                }
            })
            .collect()
    }

    #[test]
    fn fit_of_untouched_colors_is_neutral() {
        let correction = fit(&samples(|c| c));
        for (_, rgb) in PALETTE {
            let c = rgb.map(|v| v as f32);
            let out = correction.apply(c);
            for k in 0..3 {
                assert!((out[k] - c[k]).abs() < 1.5, "{c:?} -> {out:?}");
            }
        }
    }

    #[test]
    fn fit_recovers_a_mix_and_a_curve() {
        let truth = Correction {
            enabled: true,
            saved_at: None,
            matrix: [[0.9, 0.05, 0.0], [0.0, 0.7, 0.05], [0.02, 0.0, 0.8]],
            gamma: [1.2, 1.5, 0.9],
        };
        let fitted = fit(&samples(|c| {
            truth
                .apply(c.map(|v| v as f32 * 255.0))
                .map(|v| v as f64 / 255.0)
        }));
        // Colors that are not in the palette.
        for c in [[230.0, 180.0, 40.0], [60.0, 90.0, 200.0], [150.0; 3]] {
            let (want, got) = (truth.apply(c), fitted.apply(c));
            for k in 0..3 {
                assert!((want[k] - got[k]).abs() < 6.0, "{c:?}: {want:?} {got:?}");
            }
        }
    }

    #[test]
    fn fit_survives_useless_samples() {
        let black = Sample {
            reference: [0.0; 3],
            adjusted: [0.0; 3],
        };
        for set in [vec![], vec![black; 6]] {
            let correction = fit(&set);
            assert_eq!(correction.matrix, IDENTITY);
            assert!(correction.gamma.iter().all(|g| g.is_finite()));
        }
    }
}
