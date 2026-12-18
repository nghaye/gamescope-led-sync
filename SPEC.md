# SPEC — gamescope-led-sync 1.0

What the code cannot say by itself: domain rules, external contracts and the
reasons behind them. Vocabulary: [GLOSSARY.md](./GLOSSARY.md). Architecture
decision: [ADR 0001](./docs/adr/0001-daemon-serves-the-configuration-page.md).
User documentation: [README.md](./README.md).

## 1. Parts

| Part | Role |
| ---- | ---- |
| Daemon (`src/`) | Captures gamescope, computes the colors, drives WLED, owns the config file, serves the page and the API |
| Configuration page (`web/`) | Plain HTML, CSS and JavaScript embedded in the binary. No framework, no build step |
| Plugin (`plugin/`) | Decky Loader extension: installs the daemon, shows status and quick controls, displays the calibration color or a game screenshot on the TV |

The daemon runs four kinds of threads around one shared state:

- **capture** (main thread) owns PipeWire and publishes the newest frame;
- **engine** ticks at `capture.fps`, computes the colors and sends them;
- **hdr** asks gamescope twice per second whether the content is HDR;
- **http** workers answer the page and the plugin.

The engine is independent of the capture, so the file reload, the keepalive and
the editor keep working while no gamescope session exists.

## 2. Configuration file

One TOML file holds everything. Lookup: `--config`, then
`$XDG_CONFIG_HOME/gamescope-led-sync/config.toml` (default `~/.config`), then
built-in defaults. Schema, defaults and bounds: `src/config.rs`, documented in
`deploy/config.toml.example`.

- Unknown keys are errors, so a typo cannot pass silently.
- A hand edit is picked up live. An invalid edit keeps the previous config and
  its error is shown on the page.
- The daemon is the only program that writes the file. It writes atomically,
  with mode 0600, and does not preserve comments.
- A file that is invalid at startup (a 0.x config for instance) does not stop
  the daemon: it runs with the defaults and the page reports the error. The
  first save moves the rejected file to `config.toml.bak`.
- An explicit `--config` that is missing or invalid is fatal (exit code 2).

## 3. Layout

### 3.1 Segment geometry

Coordinates run from (0, 0) at the bottom left to (1, 1) at the top right, seen
from the front. For a segment of `leds` LEDs:

- The **available distance** goes from the start point to the screen limit along
  the direction. It must be greater than zero.
- The segment spans `length` percent **of the available distance**, divided
  equally between its LEDs. From (0.5, 0) to the left, 100 % ends at x = 0 and
  50 % at x = 0.25.
- `thickness` is a percentage of the screen **height** for every direction, so
  that all segments look equally thick. The band is centered on the segment's
  line, then pushed back inside the screen: at y = 0 and 8 %, it covers 0–8 %.

An LED takes the mean color of its cell, which always contains at least one
pixel.

### 3.2 LED numbering

- Two segments may read the same screen area: the furniture and the bottom of
  the TV do.
- Two segments may not share an LED. Such a layout is rejected.
- Unassigned LEDs are sent as black.
- A disabled segment keeps its LEDs, so they cannot be given to another one, but
  they are always sent as black. WLED still controls them when the daemon gives
  the strip back.

### 3.3 Editing

The page sends every valid change as a draft. The daemon holds one draft in
memory and shows it on the strip, even if the capture is paused. The daemon
computes the cells of the preview, so the page cannot disagree with it.

On the Light tab, the preview shows the captured image with the LEDs around the
TV. Segments that share a part of an edge are stacked outwards, in the order of
the layout. The image is only fetched when it changed and the tab is visible, at
most four times per second.

When the edited segment overlaps exactly one other, the page offers to take the
LEDs from that one: its LED range shrinks, its place on the screen does not
change. It refuses when the edited segment overlaps several others, covers one
entirely or falls in the middle of one.

A draft disappears when it is saved, closed, or when its page stops polling for
10 s.

| Mode | Strip and preview show |
| ---- | ---------------------- |
| Identify (default) | One fixed color per segment, first LED white |
| Live | The colors of the capture, which runs if it was paused |

### 3.4 Black bars

The cells are placed on the content, as if the screen stopped at the black bars.
The preview of the layout ignores them, and so does the calibration.

- Bars are black lines of the same size on two opposite sides, at most a quarter
  of the screen each. Beyond that, the image is a fade or a logo on a black
  screen, and nothing changes.
- They are left out once they lasted one second, at the smallest size seen
  meanwhile, so that a dark scene is not cropped at once.
- They come back as soon as the image reaches into **both** bars. One intact bar
  keeps the pair: subtitles are often written on the other one.

Known limits: an overlay drawn on a bar from the start, such as a performance
counter, prevents the detection. A scene whose opposite edges stay black is
cropped like bars.

## 4. Color

### 4.1 Pipeline

Cell mean → smoothness → diffusion → saturation → gamma → correction → brightness.

- Smoothness is an exponential average, `p += (1 - smoothness) · (target - p)`.
  It advances at every tick, not at every frame: gamescope only publishes a
  frame when the image changes, and the strip must still converge on a static
  screen.
- `diffusion` is the reach of a bell curve, in LEDs on each side (two standard
  deviations). It spreads a point of light and lowers its peak: at 2, an LED
  lit alone keeps 40 % of its intensity.
- Diffusion goes from a segment to the next when the LED numbers follow each
  other and one starts where the other ends on the screen. It stops at holes,
  ends and disabled segments, without darkening the last LEDs. It only applies
  to the capture.
- `gamma` is an exponent: above 1 darkens the midtones.
- `saturation_hdr` and `gamma_hdr` replace `saturation` and `gamma` while the
  content is HDR (section 6): gamescope converts it to SDR for the capture,
  which changes its look.

### 4.2 Correction

`out[c] = clamp(Σ matrix[c][k] · in[k]) ^ gamma[c]`, on values from 0 to 1. The
matrix allows mixes a per-channel gain cannot express: fixing a yellow that
leans orange without tinting the whites.

### 4.3 Calibration

1. Saturation and gamma are neutral for the whole procedure. The correction is
   off. Brightness applies.
2. Twenty colors are shown full screen on the TV, one at a time, while every
   enabled LED shows the same color. Three sliders adjust the LEDs only.
3. The reference of each color is **what the capture measures**, not the nominal
   value: gamescope converts the image when the TV is in HDR. The nominal value
   replaces a measure that is missing, uneven or implausible, and the page says
   so.
4. The correction is fitted on the colors that were not skipped, at least six.
   A light pull toward the identity keeps it stable.
5. The review compares the strip with and without the correction. Saving stores
   it with the date, enables it, and leaves saturation and gamma at 1, for SDR
   and for HDR.
   Cancelling changes nothing.

The procedure ends by itself when its page stops polling for 30 s, or when the
TV screen is dismissed with B.

Known limit: the reference is measured on the SDR Steam interface. HDR games
may keep a slight drift.

### 4.4 Trial

A screenshot of the machine fills the TV and the strip follows it **through the capture**,
like a game, even if the capture is paused. The daemon never computes colors
from the file: the trial shows what the TV and gamescope really do to the image.

- The page lists the images of one folder (JPEG, PNG, WebP, AVIF) and the folders
  next to them. The daemon reads them, because the page may be open on a phone.
  The last folder with images is kept as `trial.folder`.
- Only the home directory can be opened, without its hidden folders, and links
  that lead out of it are refused: without a password, the page is open to the
  whole local network.
- The page switches between the screenshots and turns the correction on and off.
  It is the same setting as everywhere else, so the choice is kept.
- The light settings and the layout can be changed meanwhile.
- A calibration closes the trial, and a trial cannot start during a calibration.
- It ends like a calibration: page gone for 30 s, or B on the TV.

Known limits: the Steam interface shows the images in SDR, so they say nothing
about the HDR settings. The thumbnails are the full files, so a folder of large
images loads slowly.

## 5. WLED

- UDP realtime, port 21324. Up to 490 LEDs fit in one DRGB packet. Longer
  layouts use DNRGB packets of 489 LEDs, each with its start index.
- The last colors are sent again every second while nothing changes, otherwise
  WLED leaves realtime mode after `timeout_s`.
- When the daemon stops sending (pause, editor closed, shutdown), a header with
  a zero timeout, sent three times, returns the strip to WLED at once.
- A layout that shrinks leaves LEDs lit in WLED, so packets keep covering the
  longest length sent since the strip was taken.
- **“Use main segment only”** (`if.live.mso`) makes WLED ignore every LED beyond
  its main segment. The connection test detects it. The fix is only applied on
  request.
- `POST /json/cfg` with a partial document **resets** some settings that are
  absent: gamma correction (`light.gc`) and linked remotes
  (`nw.linked_remote`). The fix sends them back unchanged. It refuses to act if
  I2C or SPI pins are in use, which a partial update may release.

Without a gamescope session, `capture.idle` decides: `preset` gives the strip
back to WLED, `keep-last` holds the last colors, `black` turns it off.

## 6. gamescope

- The capture node is found by `media.name`, not `node.name`, which some
  distributions change.
- `requested_size` makes gamescope downscale on the GPU.
- `GAMESCOPE_COLOR_APP_WANTS_HDR_FEEDBACK`, on the root window of gamescope's
  first X server, is 1 while the focused game shows HDR content, whatever the
  mode of the TV. It is absent until the first HDR content. The service has no
  `DISPLAY`, so every X server of the machine is asked.
- The stream must always be closed cleanly. A client that vanishes mid-frame can
  crash the compositor and the running game.

## 7. HTTP API

Port `web.port`, 8787 by default, on every interface. JSON only.

| Route | Purpose |
| ----- | ------- |
| `GET /api/state` | Everything but the colors |
| `GET /api/live` | Colors on the strip and status, polled ten times per second. `?editor`, `?calibration` and `?trial` keep the draft, the procedure and the trial alive. They combine with `&` |
| `GET /api/image` | The captured image, at most 320 px wide. `image` in `/api/live` changes with it |
| `POST /api/config` | Merges a partial config, validates it and saves it |
| `POST /api/capture` | `{paused}`, not persisted |
| `POST /api/draft`, `/api/draft/close` | Section 3.3 |
| `POST /api/wled/test`, `/api/wled/fix` | Section 5 |
| `POST /api/calibration/…` | `start`, `adjust`, `go`, `review`, `compare`, `save`, `cancel` |
| `GET /api/folder`, `/api/folder/image` | `?path=`: a folder, the saved one by default, or an image. Section 4.4 |
| `POST /api/trial`, `/api/trial/close` | `{image}`, its path. Section 4.4 |
| `GET /api/screen` | What to show on the TV: a color, a screenshot or nothing |
| `POST /api/password`, `/api/login` | Section 7.1 |
| `GET /api/qr` | QR code of the page address |
| `GET /screen` | The same, full screen, for setups without Decky |

### 7.1 Security

- The password is optional and stored as an Argon2 hash. A login returns a
  random session cookie, kept in memory. Deleting `web.password_hash` from the
  file resets a lost password.
- Requests from the machine itself need no password: the plugin uses that.
- There is no TLS. The password keeps curious people of the local network out;
  it does not protect against someone who listens to the traffic.
- Requests are accepted only for an IP address, `localhost` or the machine's own
  name in `Host`, against DNS rebinding. Writes require a JSON content type, so
  another web site cannot forge them.

## 8. Plugin

- At load, the plugin compares its embedded payload with the installed files,
  then installs or updates the daemon if they differ. Without a payload
  (development install), it does nothing.
- Decky calls `_uninstall` before an **update** too. The removal is therefore
  always followed by the installation made by the new version at load.
- Uninstalling keeps the config file.
- Decky runs as root and gives the backend no user session: `systemctl --user`
  needs `XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS` filled in.
- The backend polls `/api/screen` and emits an event. The frontend then opens a
  full-screen route. Leaving it cancels the calibration or closes the trial.

## 9. Release

One version for everything, `Cargo.toml` being the reference.
`scripts/version.sh X.Y.Z` writes it everywhere and `scripts/version.sh` checks
it. CI builds the plugin zip on every change, and a `vX.Y.Z` tag publishes it as
a GitHub release. Target: x86_64 Linux, glibc.

## 10. Prototype defects fixed by this version

- The last LEDs of the TV and all the furniture LEDs stayed dark when WLED used
  its main segment only, without any hint.
- After a gamescope session ended, the daemon blocked while waiting for the next
  one: `keep-last` and `black` stopped after two seconds and file changes were
  ignored.
- On a static image the smoothing stopped halfway, leaving wrong colors.
- The plugin described gamma and smoothness backwards.
- The plugin rewrote the whole file from a copy read when it was opened, losing
  any change made elsewhere.
- The same validation existed in Rust and in Python.

## 11. Out of scope

Several WLED controllers, diagonal segments, TLS, HDR color
science, distribution packages.
