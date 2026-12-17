//! Black bars around the content, as in a letterboxed cutscene (SPEC §3.4).

use crate::layout::Frame;

/// Brightest channel of a pixel that still counts as black.
const BLACK: f32 = 8.0;
/// Bars must last this long before they are removed, in seconds.
const HOLD: f32 = 1.0;

/// The bars on two opposite sides, which have the same size.
#[derive(Default)]
struct Pair {
    size: usize,
    /// Smallest size seen since the bars look larger than `size`.
    candidate: usize,
    waited: f32,
}

impl Pair {
    /// `first` and `second` are the black lines from each side. They go up to
    /// `limit` + 1, which means that the image is too dark to tell.
    fn track(&mut self, first: usize, second: usize, limit: usize, elapsed: f32) {
        // One intact bar is enough to keep both: subtitles are often written
        // on the other one.
        self.size = self.size.min(first.max(second));
        let both = first.min(second);
        if both > limit {
            return; // a fade to black, or a logo on a black screen
        }
        if both <= self.size {
            self.waited = 0.0;
            return;
        }
        if self.waited == 0.0 {
            self.candidate = both;
        }
        self.candidate = self.candidate.min(both);
        self.waited += elapsed;
        if self.waited >= HOLD {
            self.size = self.candidate;
            self.waited = 0.0;
        }
    }
}

#[derive(Default)]
pub struct Bars {
    /// Black lines seen from the left, right, top and bottom.
    seen: [usize; 4],
    sides: Pair,
    ends: Pair,
}

/// Wider than any usual format: 2.76:1 on a 16:10 screen needs 21 %.
fn limit(size: usize) -> usize {
    size / 4
}

impl Bars {
    /// Look at a new frame, one pixel out of `step` in each direction.
    pub fn look(&mut self, frame: &Frame, step: usize) {
        let step = step.max(1);
        let (w, h) = (frame.width, frame.height);
        let lit = |x, y| frame.pixel(x, y).iter().any(|v| *v > BLACK);
        let column = |x: usize| (0..h).step_by(step).any(|y| lit(x, y));
        let row = |y: usize| (0..w).step_by(step).any(|x| lit(x, y));
        let count = |size: usize, lit: &dyn Fn(usize) -> bool| {
            let limit = limit(size);
            (0..=limit)
                .step_by(step)
                .find(|i| lit(*i))
                .unwrap_or(limit + 1)
        };
        self.seen = [
            count(w, &column),
            count(w, &|x| column(w - 1 - x)),
            count(h, &row),
            count(h, &|y| row(h - 1 - y)),
        ];
    }

    /// Advance by `elapsed` seconds, also without a new frame: a static image
    /// has none. Returns the size of the bars on the left and right, then on
    /// the top and bottom, in pixels.
    pub fn track(&mut self, frame: &Frame, elapsed: f32) -> (usize, usize) {
        let [left, right, top, bottom] = self.seen;
        self.sides.track(left, right, limit(frame.width), elapsed);
        self.ends.track(top, bottom, limit(frame.height), elapsed);
        (self.sides.size, self.ends.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 64x36, black except the rows and columns of the content.
    fn image(x: std::ops::Range<usize>, y: std::ops::Range<usize>) -> Frame {
        let mut frame = Frame {
            data: vec![0; 64 * 36 * 4],
            width: 64,
            height: 36,
            stride: 256,
        };
        for y in y {
            frame.data[y * 256 + x.start * 4..y * 256 + x.end * 4].fill(90);
        }
        frame
    }

    /// Show an image for some seconds.
    fn show(bars: &mut Bars, frame: &Frame, seconds: f32) -> (usize, usize) {
        bars.look(frame, 1);
        let mut size = (0, 0);
        for _ in 0..(seconds * 10.0) as usize {
            size = bars.track(frame, 0.1);
        }
        size
    }

    #[test]
    fn lasting_bars_are_found_and_dropped_at_once() {
        let mut bars = Bars::default();
        let cutscene = image(0..64, 5..31);
        assert_eq!(show(&mut bars, &cutscene, 0.5), (0, 0), "too early");
        assert_eq!(show(&mut bars, &cutscene, 1.0), (0, 5));
        assert_eq!(show(&mut bars, &image(0..64, 0..36), 0.1), (0, 0));
        assert_eq!(show(&mut bars, &image(8..56, 0..36), 1.5), (8, 0), "4:3");
    }

    #[test]
    fn subtitles_and_fades_keep_the_bars() {
        let mut bars = Bars::default();
        let mut cutscene = image(0..64, 5..31);
        show(&mut bars, &cutscene, 1.5);
        assert_eq!(show(&mut bars, &image(0..0, 0..0), 5.0), (0, 5), "fade");
        cutscene.data[33 * 256 + 100..33 * 256 + 150].fill(255);
        assert_eq!(show(&mut bars, &cutscene, 5.0), (0, 5), "subtitles");
    }

    #[test]
    fn dark_images_are_not_bars() {
        let mut bars = Bars::default();
        assert_eq!(show(&mut bars, &image(0..0, 0..0), 5.0), (0, 0));
        assert_eq!(show(&mut bars, &image(25..40, 14..20), 5.0), (0, 0), "logo");
        assert_eq!(show(&mut bars, &image(0..64, 9..36), 5.0), (0, 0), "sky");
    }
}
