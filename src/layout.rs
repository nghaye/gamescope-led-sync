//! Segments on the screen: validation, the cell each LED reads, and the
//! colors of those cells (SPEC §3).

use {
    crate::{
        color::Rgb,
        config::{Direction, Segment},
    },
    std::collections::HashSet,
};

/// WLED's own limit on ESP32.
pub const MAX_LEDS: usize = 8192;

/// A cell in screen coordinates: origin at the bottom left, 1 is the full
/// width or height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Cell {
    /// The same cell when the screen is reduced by `x` on the left and right
    /// and by `y` on the top and bottom.
    pub fn inset(self, x: f64, y: f64) -> Cell {
        let (width, height) = (1.0 - 2.0 * x, 1.0 - 2.0 * y);
        Cell {
            x0: x + self.x0 * width,
            y0: y + self.y0 * height,
            x1: x + self.x1 * width,
            y1: y + self.y1 * height,
        }
    }
}

/// A BGRx image.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub data: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
}

/// Distance from the start point to the screen limit along the direction.
fn available(s: &Segment) -> f64 {
    let [x, y] = s.start;
    match s.direction {
        Direction::Right => 1.0 - x,
        Direction::Left => x,
        Direction::Up => 1.0 - y,
        Direction::Down => y,
    }
}

pub fn validate(segments: &[Segment]) -> Result<(), String> {
    let mut names = HashSet::new();
    for s in segments {
        let name = &s.name;
        if name.trim().is_empty() {
            return Err("every segment needs a name".into());
        }
        if !names.insert(name) {
            return Err(format!("two segments are named “{name}”"));
        }
        if s.leds == 0 {
            return Err(format!("“{name}” needs at least one LED"));
        }
        if s.first_led.saturating_add(s.leds) > MAX_LEDS {
            return Err(format!("“{name}” goes beyond LED {}", MAX_LEDS - 1));
        }
        if !s.start.iter().all(|v| (0.0..=1.0).contains(v)) {
            return Err(format!("“{name}”: the start point must be between 0 and 1"));
        }
        for (label, value) in [("thickness", s.thickness), ("length", s.length)] {
            if !(value > 0.0 && value <= 100.0) {
                return Err(format!(
                    "“{name}”: the {label} must be above 0 and at most 100 %"
                ));
            }
        }
        if available(s) <= 0.0 {
            return Err(format!(
                "“{name}” starts at the screen limit and has no room in that direction"
            ));
        }
    }
    let mut order: Vec<&Segment> = segments.iter().collect();
    order.sort_by_key(|s| s.first_led);
    for pair in order.windows(2) {
        if pair[0].first_led + pair[0].leds > pair[1].first_led {
            return Err(format!(
                "“{}” and “{}” both use LED {}",
                pair[0].name, pair[1].name, pair[1].first_led
            ));
        }
    }
    Ok(())
}

/// How to end the overlap caused by editing one segment.
#[derive(Debug, PartialEq)]
pub struct Fix {
    /// Index of the segment to shorten, and its new LEDs.
    pub segment: usize,
    pub first_led: usize,
    pub leds: usize,
}

/// Take the LEDs that the edited segment needs from the one it overlaps. None
/// if it overlaps nothing, an explanation if there is no obvious answer.
pub fn make_room(segments: &[Segment], edited: usize) -> Option<Result<Fix, String>> {
    let range = |s: &Segment| (s.first_led, s.first_led.saturating_add(s.leds));
    let segment = segments.get(edited)?;
    let (start, end) = range(segment);
    let overlapped: Vec<usize> = (0..segments.len())
        .filter(|&i| {
            let (first, last) = range(&segments[i]);
            i != edited && first.max(start) < last.min(end)
        })
        .collect();
    let (name, &other) = (&segment.name, overlapped.first()?);
    if overlapped.len() > 1 {
        let names: Vec<String> = overlapped
            .iter()
            .map(|&i| format!("“{}”", segments[i].name))
            .collect();
        return Some(Err(format!(
            "“{name}” overlaps several segments: {}.",
            names.join(", ")
        )));
    }
    let (first, last) = range(&segments[other]);
    let (first_led, stop) = match (first < start, last > end) {
        (false, true) => (end, last),
        (true, false) => (first, start),
        (false, false) => {
            return Some(Err(format!(
                "“{}” would have no LED left.",
                segments[other].name
            )));
        },
        (true, true) => {
            return Some(Err(format!(
                "“{name}” is in the middle of “{}”.",
                segments[other].name
            )));
        },
    };
    Some(Ok(Fix {
        segment: other,
        first_led,
        leds: stop - first_led,
    }))
}

/// Length of the strip covered by the layout.
pub fn strip_len(segments: &[Segment]) -> usize {
    segments
        .iter()
        .map(|s| s.first_led + s.leds)
        .max()
        .unwrap_or(0)
}

/// Screen position of the end of a segment.
fn end(s: &Segment) -> [f64; 2] {
    let [x, y] = s.start;
    let span = available(s) * s.length / 100.0;
    match s.direction {
        Direction::Right => [x + span, y],
        Direction::Left => [x - span, y],
        Direction::Up => [x, y + span],
        Direction::Down => [x, y - span],
    }
}

/// The enabled segments in LED order, grouped where the strip goes on without
/// interruption: the next LED is at the next place on the screen.
pub fn chains(segments: &[Segment]) -> Vec<Vec<&Segment>> {
    // Positions may have been typed with two decimals.
    const SAME_PLACE: f64 = 0.01;

    let mut order: Vec<&Segment> = segments.iter().filter(|s| s.enabled).collect();
    order.sort_by_key(|s| s.first_led);
    let mut chains: Vec<Vec<&Segment>> = Vec::new();
    for s in order {
        let follows = |previous: &&Segment| {
            let end = end(previous);
            previous.first_led + previous.leds == s.first_led
                && (0..2).all(|i| (end[i] - s.start[i]).abs() <= SAME_PLACE)
        };
        match chains.last_mut() {
            Some(chain) if chain.last().is_some_and(follows) => chain.push(s),
            _ => chains.push(vec![s]),
        }
    }
    chains
}

/// The cell of each LED, in LED order. `aspect` is width / height.
pub fn cells(s: &Segment, aspect: f64) -> Vec<Cell> {
    let [x, y] = s.start;
    let span = available(s) * s.length / 100.0;
    // The band is centered on the line, then pushed back inside the screen.
    let band = |center: f64, size: f64| {
        let size = size.min(1.0);
        let low = (center - size / 2.0).clamp(0.0, 1.0 - size);
        (low, low + size)
    };
    let thickness = s.thickness / 100.0;
    (0..s.leds)
        .map(|i| {
            let a = span * i as f64 / s.leds as f64;
            let b = span * (i + 1) as f64 / s.leds as f64;
            let (x0, x1, y0, y1) = match s.direction {
                Direction::Right => (x + a, x + b, 0.0, 0.0),
                Direction::Left => (x - b, x - a, 0.0, 0.0),
                Direction::Up => (0.0, 0.0, y + a, y + b),
                Direction::Down => (0.0, 0.0, y - b, y - a),
            };
            match s.direction {
                Direction::Right | Direction::Left => {
                    let (y0, y1) = band(y, thickness);
                    Cell { x0, y0, x1, y1 }
                },
                Direction::Up | Direction::Down => {
                    let (x0, x1) = band(x, thickness / aspect);
                    Cell { x0, y0, x1, y1 }
                },
            }
        })
        .collect()
}

impl Frame {
    pub fn aspect(&self) -> f64 {
        if self.height == 0 {
            16.0 / 9.0
        } else {
            self.width as f64 / self.height as f64
        }
    }

    pub fn is_usable(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.stride >= self.width * 4
            && self.data.len() >= self.stride * (self.height - 1) + self.width * 4
    }

    pub fn pixel(&self, x: usize, y: usize) -> Rgb {
        let i = y * self.stride + x * 4;
        [
            self.data[i + 2] as f32,
            self.data[i + 1] as f32,
            self.data[i] as f32,
        ]
    }

    /// The image as a BMP file, reduced to at most `max_width` by dropping
    /// pixels. Browsers read it, and it costs a game nothing but a copy.
    pub fn bmp(&self, max_width: usize) -> Vec<u8> {
        const HEADER: usize = 54;
        let width = self.width.min(max_width);
        let height = (self.height * width / self.width).max(1);
        let row = (width * 3).next_multiple_of(4);
        let size = HEADER + row * height;

        let mut out = Vec::with_capacity(size);
        out.extend(b"BM");
        // File size, reserved, pixel offset, then the 40-byte info header: its
        // size, the dimensions, 1 plane of 24 bits, no compression.
        for v in [size, 0, HEADER, 40, width, height, 1 | 24 << 16] {
            out.extend((v as u32).to_le_bytes());
        }
        out.resize(HEADER, 0);
        // From the bottom row to the top one, in BGR like the capture.
        for y in (0..height).rev() {
            let line = y * self.height / height * self.stride;
            for x in 0..width {
                let i = line + x * self.width / width * 4;
                out.extend_from_slice(&self.data[i..i + 3]);
            }
            out.resize(HEADER + row * (height - y), 0);
        }
        out
    }

    /// Visit the pixels of a cell, one out of `step` in each direction, and
    /// always at least one.
    pub fn visit(&self, cell: &Cell, step: usize, mut f: impl FnMut(Rgb)) {
        let range = |low: f64, high: f64, size: usize| {
            let first = ((low * size as f64).round() as usize).min(size - 1);
            let last = ((high * size as f64).round() as usize).clamp(first + 1, size);
            (first..last).step_by(step.max(1))
        };
        // Image rows go down, screen coordinates go up.
        for y in range(1.0 - cell.y1, 1.0 - cell.y0, self.height) {
            for x in range(cell.x0, cell.x1, self.width) {
                f(self.pixel(x, y));
            }
        }
    }

    pub fn mean(&self, cell: &Cell, step: usize) -> Rgb {
        let mut sum = [0f32; 3];
        let mut count = 0f32;
        self.visit(cell, step, |p| {
            for c in 0..3 {
                sum[c] += p[c];
            }
            count += 1.0;
        });
        sum.map(|v| v / count)
    }
}

#[cfg(test)]
mod tests {
    use {super::*, crate::config::tests::segment};

    const WIDE: f64 = 16.0 / 9.0;

    #[test]
    fn chains_follow_the_strip_around_corners() {
        let at = |name: &str, first_led, start, direction| Segment {
            name: name.into(),
            first_led,
            ..placed(start, direction, 10)
        };
        // In another order than the strip.
        let mut segments = vec![
            at("top", 20, [0.0, 1.0], Direction::Right),
            at("bottom", 0, [0.5, 0.0], Direction::Left),
            at("left", 10, [0.0, 0.0], Direction::Up),
            at("elsewhere", 30, [0.0, 1.0], Direction::Down), // not where top ends
            at("after a hole", 41, [0.0, 0.0], Direction::Right),
        ];
        let names = |segments: &[Segment]| -> Vec<String> {
            let join = |c: &Vec<&Segment>| {
                let names: Vec<&str> = c.iter().map(|s| s.name.as_str()).collect();
                names.join("+")
            };
            chains(segments).iter().map(join).collect()
        };
        assert_eq!(
            names(&segments),
            ["bottom+left+top", "elsewhere", "after a hole"]
        );
        segments[2].enabled = false;
        assert_eq!(
            names(&segments),
            ["bottom", "top", "elsewhere", "after a hole"]
        );
    }

    #[test]
    fn make_room_shortens_the_one_overlapped_segment() {
        // Ranges of segments a, b, c...; the edited one is given by its index.
        let room = |ranges: &[(usize, usize)], edited| {
            let segments: Vec<Segment> = ranges
                .iter()
                .zip(["a", "b", "c"])
                .map(|(&(first, leds), name)| segment(name, first, leds))
                .collect();
            make_room(&segments, edited)
        };
        let fix = |segment, first_led, leds| {
            Some(Ok(Fix {
                segment,
                first_led,
                leds,
            }))
        };
        // The edited segment grew over the start of the next one...
        assert_eq!(room(&[(0, 40), (38, 46), (84, 84)], 0), fix(1, 40, 44));
        // ...or moved over the end of the previous one.
        assert_eq!(room(&[(0, 38), (36, 48), (84, 84)], 1), fix(0, 0, 36));
        assert_eq!(room(&[(0, 38), (38, 46)], 0), None, "neighbors");
        assert_eq!(room(&[(0, 38)], 5), None);
        assert_eq!(room(&[(usize::MAX, 9), (0, 3)], 0), None);

        let refusal =
            |ranges: &[(usize, usize)], edited| room(ranges, edited).unwrap().unwrap_err();
        let several = refusal(&[(0, 90), (38, 46), (84, 84)], 0);
        assert!(several.contains("“b”, “c”"), "{several}");
        assert!(refusal(&[(0, 90), (38, 46)], 0).contains("no LED left"));
        assert!(refusal(&[(10, 5), (0, 46)], 0).contains("middle"));
    }

    #[test]
    fn bmp_skips_the_padding_and_shrinks() {
        // 3x2 pixels numbered 0 to 5 in blue, rows padded to 16 bytes.
        let mut frame = Frame {
            data: vec![99; 32],
            width: 3,
            height: 2,
            stride: 16,
        };
        for i in 0..6 {
            let at = i / 3 * 16 + i % 3 * 4;
            frame.data[at..at + 3].copy_from_slice(&[i as u8, 10, 20]);
        }
        let bmp = frame.bmp(100);
        assert_eq!(bmp.len(), 54 + 2 * 12);
        assert_eq!(bmp[..6], [b'B', b'M', 78, 0, 0, 0]);
        assert_eq!(bmp[18..30], [3, 0, 0, 0, 2, 0, 0, 0, 1, 0, 24, 0]);
        // Bottom row first, each padded to 12 bytes.
        assert_eq!(bmp[54..66], [3, 10, 20, 4, 10, 20, 5, 10, 20, 0, 0, 0]);
        assert_eq!(bmp[66..69], [0, 10, 20]);
        assert_eq!(frame.bmp(1)[54..], [0, 10, 20, 0]);
    }

    fn placed(start: [f64; 2], direction: Direction, leds: usize) -> Segment {
        Segment {
            start,
            direction,
            ..segment("s", 0, leds)
        }
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn full_length_reaches_the_screen_limit_in_every_direction() {
        for (direction, start, end) in [
            (Direction::Right, [0.25, 0.5], 1.0),
            (Direction::Left, [0.25, 0.5], 0.0),
            (Direction::Up, [0.5, 0.25], 1.0),
            (Direction::Down, [0.5, 0.25], 0.0),
        ] {
            let last = *cells(&placed(start, direction, 7), WIDE).last().unwrap();
            let reached = match direction {
                Direction::Right => last.x1,
                Direction::Left => last.x0,
                Direction::Up => last.y1,
                Direction::Down => last.y0,
            };
            near(reached, end);
        }
    }

    #[test]
    fn length_is_a_share_of_the_remaining_distance() {
        let mut s = placed([0.5, 0.0], Direction::Left, 5);
        s.length = 50.0;
        let cells = cells(&s, WIDE);
        near(cells[0].x1, 0.5);
        near(cells[4].x0, 0.25);
    }

    #[test]
    fn band_is_centered_then_pushed_inside() {
        let band = |y| {
            let c = cells(&placed([0.0, y], Direction::Right, 1), WIDE)[0];
            (c.y0, c.y1)
        };
        near(band(0.0).0, 0.0);
        near(band(0.0).1, 0.08);
        near(band(0.5).0, 0.46);
        near(band(0.5).1, 0.54);
        near(band(1.0).0, 0.92);
        near(band(1.0).1, 1.0);
    }

    #[test]
    fn thickness_looks_the_same_in_both_directions() {
        let vertical = cells(&placed([0.0, 0.0], Direction::Up, 1), WIDE)[0];
        near((vertical.x1 - vertical.x0) * WIDE, 0.08);
    }

    #[test]
    fn shared_screen_area_is_fine_but_shared_leds_are_not() {
        assert!(validate(&[segment("tv", 0, 10), segment("shelf", 10, 5)]).is_ok());
        let e = validate(&[segment("shelf", 9, 5), segment("tv", 0, 10)]).unwrap_err();
        assert!(
            e.contains("tv") && e.contains("shelf") && e.contains("LED 9"),
            "{e}"
        );
    }

    #[test]
    fn invalid_segments_are_explained() {
        let cases: [(&str, fn(&mut Segment)); 8] = [
            ("name", |s| s.name = " ".into()),
            ("at least one LED", |s| s.leds = 0),
            ("beyond", |s| s.first_led = usize::MAX),
            ("start point", |s| s.start = [1.2, 0.0]),
            ("start point", |s| s.start = [f64::NAN, 0.0]),
            ("thickness", |s| s.thickness = 0.0),
            ("length", |s| s.length = 101.0),
            ("no room", |s| s.direction = Direction::Left),
        ];
        for (expected, change) in cases {
            let mut s = segment("s", 0, 3);
            change(&mut s);
            let e = validate(&[s]).unwrap_err();
            assert!(e.contains(expected), "{e}");
        }
    }

    /// 4x2 image: left half red, right half blue, with the bottom row darker.
    fn image() -> Frame {
        let mut data = Vec::new();
        for level in [200u8, 100] {
            for x in 0..4 {
                data.extend(if x < 2 {
                    [0, 0, level, 0]
                } else {
                    [level, 0, 0, 0]
                });
            }
            data.extend([9; 4]); // row padding
        }
        Frame {
            data,
            width: 4,
            height: 2,
            stride: 20,
        }
    }

    #[test]
    fn cells_read_the_right_pixels() {
        let frame = image();
        assert!(frame.is_usable());
        let mut s = placed([0.0, 0.0], Direction::Right, 2);
        s.thickness = 50.0;
        let colors = |s: &Segment| -> Vec<Rgb> {
            cells(s, frame.aspect())
                .iter()
                .map(|c| frame.mean(c, 1))
                .collect()
        };
        assert_eq!(colors(&s), [[100.0, 0.0, 0.0], [0.0, 0.0, 100.0]]);
        s.start = [1.0, 1.0];
        s.direction = Direction::Left;
        assert_eq!(colors(&s), [[0.0, 0.0, 200.0], [200.0, 0.0, 0.0]]);
    }

    #[test]
    fn cells_smaller_than_a_pixel_still_have_a_color() {
        let frame = image();
        for start in [[0.0, 0.0], [0.999, 1.0]] {
            let mut s = placed(start, Direction::Right, 300);
            s.thickness = 0.1;
            for cell in cells(&s, frame.aspect()) {
                assert!(frame.mean(&cell, 3).iter().all(|v| v.is_finite()));
            }
        }
    }
}
