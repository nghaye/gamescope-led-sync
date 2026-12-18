//! The engine decides, at every tick, what the strip shows, and sends it
//! (SPEC §3.3, §4.1, §5).

use {
    crate::{
        app::{App, CaptureState, State},
        bars::Bars,
        color::{self, Correction, Rgb},
        config::{Idle, Segment},
        layout::{self, Cell, Frame},
        output::Strip,
    },
    std::{
        thread::sleep,
        time::{Duration, Instant},
    },
};

const RELOAD_EVERY: Duration = Duration::from_millis(500);

/// Fixed colors of the identify mode, one per segment.
const IDENTIFY: [[u8; 3]; 8] = [
    [255, 40, 40],
    [40, 110, 255],
    [40, 220, 70],
    [255, 190, 0],
    [200, 50, 255],
    [0, 210, 210],
    [255, 110, 0],
    [255, 70, 150],
];

pub fn identify_color(segment: usize) -> [u8; 3] {
    IDENTIFY[segment % IDENTIFY.len()]
}

/// What to do with the strip after a tick.
#[derive(Debug, PartialEq)]
pub enum Action {
    Show(Vec<[u8; 3]>),
    Release,
}

#[derive(Default)]
pub struct Engine {
    /// Cells of the enabled LEDs, for the segments, image and bars below.
    cells: Vec<(usize, Cell)>,
    /// How many of these cells follow each other without interruption.
    runs: Vec<usize>,
    segments: Vec<Segment>,
    size: (usize, usize),
    bars: Bars,
    /// Their size on the sides and on the top and bottom, in pixels.
    margins: (usize, usize),
    frame_number: u64,
    /// Mean of each cell in the newest frame.
    target: Vec<Rgb>,
    smoothed: Vec<Rgb>,
    /// Last colors of the capture, for `keep-last`.
    last: Option<Vec<[u8; 3]>>,
}

impl Engine {
    /// `frame` is the newest image and its number, if the capture runs.
    pub fn tick(&mut self, state: &mut State, frame: Option<(&Frame, u64)>) -> Action {
        let mut action = self.choose(state, frame);
        // Whatever the mode, a disabled segment stays off.
        if let Action::Show(colors) = &mut action {
            let segments = match &state.draft {
                Some(draft) if state.calibration.is_none() => &draft.segments,
                _ => &state.config.segments,
            };
            for s in segments.iter().filter(|s| !s.enabled) {
                // `keep-last` may hold the colors of a shorter strip.
                for color in colors.iter_mut().skip(s.first_led).take(s.leds) {
                    *color = [0; 3];
                }
            }
        }
        action
    }

    fn choose(&mut self, state: &mut State, frame: Option<(&Frame, u64)>) -> Action {
        let fresh = frame.filter(|(_, number)| *number != self.frame_number);
        let brightness = state.config.light.brightness as f32;

        if let Some(calibration) = &mut state.calibration {
            if let Some((frame, number)) = fresh {
                calibration.measure(frame);
                self.frame_number = number;
                self.segments.clear(); // recompute the means afterwards
            }
            let rgb = color::to_u8(calibration.strip_color().map(|v| v * brightness));
            return Action::Show(paint(&state.config.segments, |_, _| rgb));
        }

        let (segments, live) = match &state.draft {
            Some(draft) => (&draft.segments, draft.live),
            None => (&state.config.segments, true),
        };
        if !live {
            return Action::Show(paint(segments, |segment, led| {
                if led == 0 {
                    [255; 3]
                } else {
                    identify_color(segment)
                }
            }));
        }
        if state.paused && state.draft.is_none() && state.trial.is_none() {
            self.smoothed.clear();
            return Action::Release;
        }

        let Some((frame, number)) = frame else {
            self.smoothed.clear();
            return match (state.config.capture.idle, &self.last) {
                (Idle::KeepLast, Some(colors)) => Action::Show(colors.clone()),
                (Idle::Black, Some(colors)) => Action::Show(vec![[0; 3]; colors.len()]),
                _ => Action::Release,
            };
        };

        let size = (frame.width, frame.height);
        let step = frame.height / state.config.capture.sample_height as usize;
        let fresh = number != self.frame_number;
        if self.size != size {
            self.bars = Bars::default();
        }
        let moved = self.segments != *segments || self.size != size;
        if fresh || moved {
            self.bars.look(frame, step);
        }
        let margins = self
            .bars
            .track(frame, 1.0 / state.config.capture.fps as f32);
        let cropped = self.margins != margins;
        if moved || cropped {
            self.segments = segments.clone();
            self.size = size;
            self.margins = margins;
            let (width, height) = (size.0 as f64, size.1 as f64);
            let (x, y) = (margins.0 as f64, margins.1 as f64);
            let aspect = (width - 2.0 * x) / (height - 2.0 * y);
            let chains = layout::chains(segments);
            self.runs = chains
                .iter()
                .map(|chain| chain.iter().map(|s| s.leds).sum())
                .collect();
            self.cells = chains
                .into_iter()
                .flatten()
                .flat_map(|s| (s.first_led..).zip(layout::cells(s, aspect)))
                .map(|(led, cell)| (led, cell.inset(x / width, y / height)))
                .collect();
        }
        if moved || cropped || fresh {
            self.frame_number = number;
            self.target = self
                .cells
                .iter()
                .map(|(_, cell)| frame.mean(cell, step))
                .collect();
        }
        if moved || self.smoothed.len() != self.target.len() {
            self.smoothed = self.target.clone();
        }
        let pace = 1.0 - state.config.light.smoothness as f32;
        for (now, target) in self.smoothed.iter_mut().zip(&self.target) {
            for c in 0..3 {
                now[c] += pace * (target[c] - now[c]);
            }
        }
        let light = &state.config.light;
        let correction: &Correction = &state.config.correction;
        let mut colors = vec![[0; 3]; layout::strip_len(segments)];
        let mut first = 0;
        for &leds in &self.runs {
            let run = first..first + leds;
            let diffused = color::diffuse(&self.smoothed[run.clone()], light.diffusion as f32);
            for ((led, _), color) in self.cells[run].iter().zip(diffused) {
                colors[*led] = color::grade(color, light, state.hdr, correction);
            }
            first += leds;
        }
        self.last = Some(colors.clone());
        Action::Show(colors)
    }
}

/// One color per LED from its segment index and its rank in the segment.
fn paint(segments: &[Segment], color: impl Fn(usize, usize) -> [u8; 3]) -> Vec<[u8; 3]> {
    let mut colors = vec![[0; 3]; layout::strip_len(segments)];
    for (i, s) in segments.iter().enumerate() {
        for led in 0..s.leds {
            colors[s.first_led + led] = color(i, led);
        }
    }
    colors
}

/// Run until the daemon stops, then give the strip back to WLED.
pub fn run(app: &App) {
    let mut engine = Engine::default();
    let mut strip = Strip::new(app.dry_run);
    let mut reload_at = Instant::now();
    while !app.quitting() {
        let started = Instant::now();
        let (action, wled, period) = {
            // Same lock order everywhere: the state, then the frame.
            let mut state = app.state();
            if started >= reload_at {
                state.reload();
                state.expire(started);
                reload_at = started + RELOAD_EVERY;
            }
            let slot = app.frame();
            let frame = slot
                .frame
                .as_ref()
                .filter(|_| state.capture == CaptureState::Running)
                .map(|f| (f, slot.number));
            let action = engine.tick(&mut state, frame);
            state.colors = match &action {
                Action::Show(colors) => colors.clone(),
                Action::Release => Vec::new(),
            };
            state.sending = strip.is_active();
            state.wled_error = strip.error.clone();
            let period = Duration::from_secs_f64(1.0 / state.config.capture.fps);
            (action, state.config.wled.clone(), period)
        };
        match action {
            Action::Show(colors) => strip.show(&wled, &colors),
            Action::Release => strip.release(),
        }
        sleep(period.saturating_sub(started.elapsed()));
    }
    strip.release();
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{
            app::{Draft, tests::app},
            calibration::Calibration,
            config::tests::segment,
        },
    };

    fn flat(level: u8) -> Frame {
        Frame {
            data: vec![level; 32 * 18 * 4],
            width: 32,
            height: 18,
            stride: 128,
        }
    }

    fn shown(action: Action) -> Vec<[u8; 3]> {
        match action {
            Action::Show(colors) => colors,
            Action::Release => panic!("the strip was released"),
        }
    }

    /// Two segments with a hole of one LED between them.
    fn setup(tag: &str) -> (App, Engine) {
        let (app, _) = app(tag, None);
        {
            let mut s = app.state();
            s.config.segments = vec![segment("a", 0, 2), segment("b", 3, 2)];
            s.config.light.smoothness = 0.5;
        }
        (app, Engine::default())
    }

    #[test]
    fn a_disabled_segment_is_off_in_every_mode() {
        let (app, mut engine) = setup("disabled");
        let mut s = app.state();
        let frame = flat(80);
        let mut lit = |s: &mut State, frame| {
            let colors = shown(engine.tick(s, frame));
            assert_eq!(colors.len(), 5);
            colors.iter().map(|c| *c != [0; 3]).collect::<Vec<_>>()
        };
        assert_eq!(
            lit(&mut s, Some((&frame, 1))),
            [true, true, false, true, true]
        );
        s.config.segments[1].enabled = false;
        let off = [true, true, false, false, false];
        s.config.capture.idle = Idle::KeepLast;
        assert_eq!(lit(&mut s, None), off, "keep-last");
        assert_eq!(lit(&mut s, Some((&frame, 1))), off, "capture");
        s.draft = Some(Draft {
            segments: s.config.segments.clone(),
            live: false,
            seen: Instant::now(),
        });
        assert_eq!(lit(&mut s, None), off, "identify");
        s.draft = None;
        s.calibration = Some(Calibration::new());
        assert_eq!(lit(&mut s, None), off, "calibration");
    }

    #[test]
    fn diffusion_stays_within_connected_enabled_segments() {
        let (app, mut engine) = setup("diffusion");
        let mut s = app.state();
        // a and b share a corner; c reads the same place as a, after a hole.
        let mut b = segment("b", 4, 4);
        b.start = [1.0, 0.0];
        b.direction = crate::config::Direction::Up;
        s.config.segments = vec![segment("a", 0, 4), b, segment("c", 9, 4)];
        s.config.light.diffusion = 2.0;
        // Only the left half of the screen is lit: the first LEDs of a and c.
        let mut frame = flat(0);
        for row in frame.data.chunks_mut(128) {
            row[..64].fill(200);
        }
        let colors = shown(engine.tick(&mut s, Some((&frame, 1))));
        let level: Vec<u8> = colors.iter().map(|c| c[0]).collect();
        assert!(level[1] < 200 && level[2] > 0 && level[4] > 0, "{level:?}");
        assert_eq!(level[8], 0, "unassigned");

        // Disabled: off, and without any effect on its neighbors.
        s.config.segments[0].enabled = false;
        let colors = shown(engine.tick(&mut s, Some((&frame, 1))));
        assert_eq!(colors[..9], [[0; 3]; 9]);
        assert!(colors[9][0] > 0);
    }

    #[test]
    fn black_bars_are_left_out() {
        let (app, mut engine) = setup("bars");
        let mut s = app.state();
        let mut frame = flat(0);
        frame.data[3 * 128..15 * 128].fill(200);
        assert_eq!(shown(engine.tick(&mut s, Some((&frame, 1))))[0], [0; 3]);
        // The image is static: the same frame, until the bars are certain.
        let mut colors = Vec::new();
        for _ in 0..60 {
            colors = shown(engine.tick(&mut s, Some((&frame, 1))));
        }
        assert_eq!(colors[0], [200; 3]);
        assert_eq!(engine.margins, (0, 3));
    }

    #[test]
    fn unassigned_leds_are_black() {
        let (app, mut engine) = setup("hole");
        let colors = shown(engine.tick(&mut app.state(), Some((&flat(80), 1))));
        assert_eq!(colors, [[80; 3], [80; 3], [0; 3], [80; 3], [80; 3]]);
    }

    #[test]
    fn smoothing_converges_on_a_static_image() {
        let (app, mut engine) = setup("static");
        let mut s = app.state();
        engine.tick(&mut s, Some((&flat(0), 1)));
        let first = shown(engine.tick(&mut s, Some((&flat(200), 2))));
        assert_eq!(first[0], [100; 3]);
        let mut last = first;
        for _ in 0..20 {
            last = shown(engine.tick(&mut s, Some((&flat(200), 2))));
        }
        assert_eq!(last[0], [200; 3], "no new frame is needed to get there");
    }

    #[test]
    fn settings_and_layout_apply_without_a_new_frame() {
        let (app, mut engine) = setup("live");
        let mut s = app.state();
        let image = flat(200);
        engine.tick(&mut s, Some((&image, 1)));
        s.config.light.brightness = 0.5;
        s.config.segments.push(segment("c", 5, 1));
        let colors = shown(engine.tick(&mut s, Some((&image, 1))));
        assert_eq!(colors.len(), 6);
        assert_eq!(colors[5], [100; 3]);
    }

    #[test]
    fn pause_releases_whatever_the_idle_behavior() {
        let (app, mut engine) = setup("pause");
        let mut s = app.state();
        engine.tick(&mut s, Some((&flat(80), 1)));
        s.paused = true;
        for idle in [Idle::Preset, Idle::KeepLast, Idle::Black] {
            s.config.capture.idle = idle;
            assert_eq!(engine.tick(&mut s, None), Action::Release);
        }
    }

    #[test]
    fn a_trial_follows_the_screen_even_when_paused() {
        let (app, mut engine) = setup("trial");
        let mut s = app.state();
        s.paused = true;
        s.trial = Some(crate::trial::Trial {
            image: String::new(),
            seen: Instant::now(),
        });
        assert_eq!(shown(engine.tick(&mut s, Some((&flat(80), 1))))[0], [80; 3]);
        s.trial = None;
        assert_eq!(engine.tick(&mut s, Some((&flat(80), 1))), Action::Release);
    }

    #[test]
    fn idle_behavior_lasts_as_long_as_there_is_no_session() {
        let (app, mut engine) = setup("idle");
        let mut s = app.state();
        s.config.capture.idle = Idle::KeepLast;
        assert_eq!(
            engine.tick(&mut s, None),
            Action::Release,
            "nothing to keep yet"
        );
        engine.tick(&mut s, Some((&flat(80), 1)));
        for _ in 0..500 {
            assert_eq!(shown(engine.tick(&mut s, None))[0], [80; 3]);
        }
        s.config.capture.idle = Idle::Black;
        assert_eq!(shown(engine.tick(&mut s, None)), vec![[0; 3]; 5]);
        s.config.capture.idle = Idle::Preset;
        assert_eq!(engine.tick(&mut s, None), Action::Release);
    }

    #[test]
    fn draft_shows_on_the_strip_even_when_paused() {
        let (app, mut engine) = setup("draft");
        let mut s = app.state();
        s.paused = true;
        s.draft = Some(Draft {
            segments: vec![segment("x", 1, 3)],
            live: false,
            seen: Instant::now(),
        });
        let colors = shown(engine.tick(&mut s, None));
        let color = identify_color(0);
        assert_eq!(colors, [[0; 3], [255; 3], color, color]);
        s.draft.as_mut().unwrap().live = true;
        assert!(s.capture_wanted());
        let colors = shown(engine.tick(&mut s, Some((&flat(80), 1))));
        assert_eq!(colors, [[0; 3], [80; 3], [80; 3], [80; 3]]);
    }

    #[test]
    fn calibration_lights_every_assigned_led_with_neutral_settings() {
        let (app, mut engine) = setup("calibration");
        let mut s = app.state();
        s.config.light.saturation = 3.0;
        s.config.light.gamma = 2.0;
        s.config.light.brightness = 0.5;
        let mut calibration = Calibration::new();
        calibration.adjust([200, 100, 50]);
        s.calibration = Some(calibration);
        let colors = shown(engine.tick(&mut s, Some((&flat(250), 1))));
        assert_eq!(colors[0], [100, 50, 25]);
        assert_eq!(colors[2], [0; 3]);
        assert!(s.calibration.as_ref().unwrap().steps[0].measured.is_some());
        s.calibration = None;
        let colors = shown(engine.tick(&mut s, Some((&flat(250), 1))));
        assert_eq!(colors[0], [123; 3], "back to the capture at once");
    }
}
