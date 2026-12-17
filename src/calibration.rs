//! The calibration procedure (SPEC §4.3): which color is shown, what the
//! capture measured for it, and how the strip had to be adjusted.

use {
    crate::{
        color::{self, Correction, Rgb, Sample},
        layout::{Cell, Frame},
    },
    std::time::Instant,
};

pub const PALETTE: [(&str, [u8; 3]); 20] = [
    ("White", [255, 255, 255]),
    ("Light gray", [191, 191, 191]),
    ("Gray", [128, 128, 128]),
    ("Dark gray", [64, 64, 64]),
    ("Red", [255, 0, 0]),
    ("Green", [0, 255, 0]),
    ("Blue", [0, 0, 255]),
    ("Yellow", [255, 255, 0]),
    ("Cyan", [0, 255, 255]),
    ("Magenta", [255, 0, 255]),
    ("Orange", [255, 128, 0]),
    ("Amber", [255, 191, 0]),
    ("Warm white", [255, 190, 120]),
    ("Cool white", [180, 210, 255]),
    ("Light skin", [241, 194, 167]),
    ("Tan skin", [198, 134, 98]),
    ("Dark skin", [110, 68, 46]),
    ("Pink", [255, 105, 180]),
    ("Violet", [130, 0, 211]),
    ("Teal", [0, 128, 128]),
];

/// Fewer colors than this do not constrain the correction enough.
pub const MIN_SAMPLES: usize = 6;

#[derive(Clone, Debug)]
pub struct Step {
    pub adjusted: [u8; 3],
    /// Mean color of the capture while this color was on the screen.
    pub measured: Option<Rgb>,
    pub done: bool,
}

#[derive(Clone, Debug)]
pub struct Review {
    pub correction: Correction,
    /// Whether the strip currently shows the corrected color.
    pub corrected: bool,
}

#[derive(Clone, Debug)]
pub struct Calibration {
    pub current: usize,
    pub steps: Vec<Step>,
    pub review: Option<Review>,
    /// Last sign of life of the page.
    pub seen: Instant,
}

impl Calibration {
    pub fn new() -> Calibration {
        Calibration {
            current: 0,
            steps: PALETTE
                .iter()
                .map(|(_, rgb)| Step {
                    adjusted: *rgb,
                    measured: None,
                    done: false,
                })
                .collect(),
            review: None,
            seen: Instant::now(),
        }
    }

    /// The color to show on the TV.
    pub fn screen_color(&self) -> [u8; 3] {
        PALETTE[self.current].1
    }

    /// What the capture sees for a step, or the nominal color without it.
    fn reference(&self, step: usize) -> Rgb {
        self.steps[step]
            .measured
            .unwrap_or(PALETTE[step].1.map(f32::from))
    }

    /// The color of the strip, before brightness.
    pub fn strip_color(&self) -> Rgb {
        match &self.review {
            None => self.steps[self.current].adjusted.map(f32::from),
            Some(review) => {
                let reference = self.reference(self.current);
                if review.corrected {
                    review.correction.apply(reference)
                } else {
                    reference
                }
            },
        }
    }

    pub fn adjust(&mut self, rgb: [u8; 3]) {
        self.steps[self.current].adjusted = rgb;
    }

    /// Leave the current color, keeping its adjustment or not.
    pub fn go(&mut self, step: usize, keep: bool) -> Result<(), String> {
        if step >= self.steps.len() {
            return Err("there is no such color".into());
        }
        if self.review.is_none() {
            self.steps[self.current].done = keep;
        }
        self.current = step;
        Ok(())
    }

    /// Fit the correction and switch to the before/after comparison.
    pub fn start_review(&mut self, keep: bool) -> Result<(), String> {
        self.steps[self.current].done = keep;
        let samples: Vec<Sample> = (0..self.steps.len())
            .filter(|&i| self.steps[i].done)
            .map(|i| Sample {
                reference: self.reference(i).map(|v| f64::from(v) / 255.0),
                adjusted: self.steps[i].adjusted.map(|v| f64::from(v) / 255.0),
            })
            .collect();
        if samples.len() < MIN_SAMPLES {
            return Err(format!(
                "at least {MIN_SAMPLES} colors are needed, {} done so far",
                samples.len()
            ));
        }
        self.review = Some(Review {
            correction: color::fit(&samples),
            corrected: true,
        });
        Ok(())
    }

    pub fn back_to_colors(&mut self) {
        self.review = None;
    }

    /// Take a new frame into account. Frames that cannot be the current color
    /// (a menu, the previous color, a black screen) are ignored.
    pub fn measure(&mut self, frame: &Frame) {
        const MAX_SPREAD: f32 = 12.0;
        const MAX_DRIFT: f32 = 100.0;

        let center = Cell {
            x0: 0.2,
            y0: 0.2,
            x1: 0.8,
            y1: 0.8,
        };
        let (mut low, mut high) = ([255f32; 3], [0f32; 3]);
        frame.visit(&center, 4, |p| {
            for c in 0..3 {
                low[c] = low[c].min(p[c]);
                high[c] = high[c].max(p[c]);
            }
        });
        let mean = frame.mean(&center, 4);
        let nominal = self.screen_color().map(f32::from);
        if (0..3)
            .all(|c| high[c] - low[c] <= MAX_SPREAD && (mean[c] - nominal[c]).abs() <= MAX_DRIFT)
        {
            self.steps[self.current].measured = Some(mean);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(rgb: [u8; 3]) -> Frame {
        Frame {
            data: [rgb[2], rgb[1], rgb[0], 0].repeat(20 * 10),
            width: 20,
            height: 10,
            stride: 80,
        }
    }

    #[test]
    fn strip_follows_the_sliders_then_the_review() {
        let mut c = Calibration::new();
        assert_eq!(c.strip_color(), [255.0; 3]);
        c.adjust([255, 200, 150]);
        assert_eq!(c.strip_color(), [255.0, 200.0, 150.0]);
        assert_eq!(c.screen_color(), [255; 3], "the TV keeps the reference");
        for step in 1..8 {
            c.go(step, true).unwrap();
            let [r, g, b] = c.screen_color();
            c.adjust([r, (g as f32 * 0.8) as u8, (b as f32 * 0.6) as u8]);
        }
        c.start_review(true).unwrap();
        c.go(0, true).unwrap();
        let corrected = c.strip_color();
        assert!(corrected[2] < 200.0, "{corrected:?}");
        c.review.as_mut().unwrap().corrected = false;
        assert_eq!(c.strip_color(), [255.0; 3]);
    }

    #[test]
    fn review_needs_enough_colors_and_ignores_skipped_ones() {
        let mut c = Calibration::new();
        for step in 1..=MIN_SAMPLES {
            c.go(step, step != 3).unwrap();
        }
        // Five kept so far, the current one is skipped.
        assert!(c.start_review(false).is_err());
        assert!(c.review.is_none());
        assert!(c.start_review(true).is_ok());
        assert!(c.go(99, true).is_err());
    }

    #[test]
    fn the_measure_replaces_the_nominal_color_only_when_plausible() {
        let mut c = Calibration::new();
        c.go(4, true).unwrap(); // red
        c.measure(&flat([0, 0, 0]));
        assert_eq!(c.steps[4].measured, None, "black is not red");
        let mut uneven = flat([250, 10, 10]);
        let middle = 5 * 80 + 10 * 4;
        uneven.data[middle..middle + 4].fill(128);
        // Sampled one pixel out of four: make sure one uneven pixel is seen.
        for x in 4..16 {
            uneven.data[2 * 80 + x * 4] = 200;
        }
        c.measure(&uneven);
        assert_eq!(c.steps[4].measured, None, "an uneven image is not a color");
        c.measure(&flat([230, 20, 10]));
        assert_eq!(c.steps[4].measured, Some([230.0, 20.0, 10.0]));
    }
}
