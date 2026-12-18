# steam-ambient-sync

Ambient light behind a TV for [gamescope](https://github.com/ValveSoftware/gamescope)
sessions. It reads the image from gamescope, computes one color per LED and
sends them to a [WLED](https://kno.wled.ge) controller on the local network. The
HDMI signal is not touched, and nothing leaves your network.

It started as a fork of
[larry0x/gamescope-led-sync](https://github.com/larry0x/gamescope-led-sync) and is
now a separate project: see [Origin](#origin).

![The Light tab: the captured image with the LEDs around it](./docs/light.png)

- **Any strip shape.** The strip is a list of segments that you place on the
  screen: around the TV, behind the speakers, along the furniture.
- **A web page to configure it**, from a phone or a computer, with a live
  preview of the screen and the LEDs.
- **Color calibration.** Match the strip to your TV on 20 colors, and a
  correction is applied from then on. Then judge it on your own screenshots.
- **A Decky plugin** for everyday controls from the Steam interface.

## Requirements

- x86_64 Linux with a gamescope session, PipeWire and `systemd --user`: SteamOS,
  Bazzite, ChimeraOS, CachyOS…
- A WLED controller on the same network.

Desktop sessions outside gamescope are not captured.

## Install

1. Download `steam-ambient-sync-decky-<version>.zip` from the
   [releases](https://github.com/nghaye/steam-ambient-sync/releases).
2. In Steam, open Decky, then its settings, enable developer mode and choose
   **Install plugin from ZIP file**.
3. Open the **Steam Ambient Sync** plugin. It shows an address and a QR code:
   open the page on a phone or a computer.
4. In **Controller**, enter the address of WLED. If the page warns that WLED
   only drives its main segment, accept the fix.
5. In **Layout**, describe the strip.

The plugin installs the service by itself, without root. Installing a newer zip
updates it, and removing the plugin removes it. The configuration is kept.

**Without Decky**, from a checkout: `scripts/install-service.sh`, then open
`http://<machine>:8787`.

### Coming from a version before 1.0

The configuration format has changed and old files are not converted. The page
tells you so, and saves the old file as `config.toml.bak` at the first change.

## Describe the strip

![The Layout tab: one color per segment, the left speaker disabled](./docs/layout.png)

A segment is a run of consecutive LEDs in a straight line.

| Setting        | Meaning                                                                         |
| -------------- | ------------------------------------------------------------------------------- |
| First LED      | Its number on the strip, from 0                                                 |
| Number of LEDs | How many LEDs the segment has                                                   |
| Start          | Where its first LED is on the screen: `(0, 0)` bottom left, `(1, 1)` top right   |
| Direction      | Where the LEDs go from there, seen from the front                               |
| Thickness      | Depth of the area that gives the color, in % of the screen height               |
| Length         | Share of the distance between the start and the edge of the screen              |

The strip follows every change at once. **Identify segments** gives each segment
its own color, with its first LED in white: the quickest way to check the
numbers and the direction. Nothing is kept until you press **Save layout**.

Click the colored square of a segment to turn its LEDs off or on again. If a
segment takes LEDs from its neighbor, the page offers to shorten the neighbor.

LEDs outside the TV can read any part of the screen. For a speaker on the left,
use the left edge like the LEDs of the TV: several segments can share an area.

## Adjust the light

The **Light** tab applies every change at once, and the preview shows the
captured image with the colors sent to the LEDs. The same sliders are in the
Decky plugin, which only shows the saturation and gamma of the current content,
SDR or HDR.

| Setting          | Effect                                                                              |
| ---------------- | ----------------------------------------------------------------------------------- |
| Brightness       | Dims the strip. It cannot go above the brightness set in WLED                       |
| Saturation       | 0 is grayscale, 1 leaves the colors unchanged                                       |
| Gamma            | Higher darkens the midtones                                                         |
| Saturation (HDR) | Replaces the saturation while the game shows HDR content                            |
| Gamma (HDR)      | Replaces the gamma while the game shows HDR content                                 |
| Smoothness       | Blends colors over time: higher follows the screen more slowly                      |
| Diffusion        | Blends neighboring LEDs: a small bright detail no longer stands out on a single LED |

The status at the top of the page tells whether the content is SDR or HDR.

Diffusion is off by default. It helps most when the strip is dense or close to
the wall; 2 to 4 LEDs is a good start.

Black bars, as in a cutscene or a 4:3 game, are left out after one second: the
LEDs then follow the edges of the image instead of staying dark.

## Calibrate the colors

![The Calibration tab: matching orange](./docs/calibration.png)

Turn the room lights down, then start the wizard from the **Calibration** tab.
The TV shows 20 colors; for each one, move the sliders until the strip matches.
At the end, compare with and without the correction before saving it. The tab then
shows the date and the values of the saved correction, which you can switch off.

The plugin displays the colors on the TV. Without Decky, open
`http://<machine>:8787/screen` on it.

The correction is computed for the image as it is when you calibrate. Switching
between SDR and HDR may need a new calibration.

## Try it on a game

In the **Calibration** tab, choose a folder of the console and pick one of its
images (JPEG, PNG, WebP or AVIF). It fills the TV and the strip follows it like a
game, even if the capture is paused. Switch the correction on and off to compare,
or adjust the **Light** tab meanwhile. Press B on the TV or close the image from
the page.

Only your home directory can be opened, without its hidden folders. Steam keeps
its screenshots in a hidden folder: copy them elsewhere, or choose another
screenshot folder in the Steam settings.

## Configuration file

Everything is in `~/.config/steam-ambient-sync/config.toml`. You can edit it by
hand: changes apply at once, and an invalid file is ignored with an explanation
on the page. See the [commented example](./deploy/config.toml.example). Saving
from the page or the plugin removes comments.

**Forgotten password:** delete the `password_hash` line. The machine itself
never needs the password. The page uses plain HTTP, so use a password you don't
use elsewhere. Without a password, anyone on your network can open the page and
see the captured image and the images of your home directory.

## Troubleshooting

| Symptom                      | Try                                                                              |
| ---------------------------- | -------------------------------------------------------------------------------- |
| Part of the strip stays dark | In WLED: Config, Sync Interfaces, Realtime, disable “Use main segment only”       |
| Strip too dim                | Raise the brightness in WLED; this program can only lower it                     |
| Anything else                | `journalctl --user -u steam-ambient-sync -f`                                     |

`steam-ambient-sync --once --dump frame.png` saves the captured image and prints
the color of each segment. `--dry-run` does everything except sending to WLED.

## Development

You need Rust, the PipeWire headers, clang, and Node 22 or later for the plugin.

```sh
cargo test
cargo run -- --dry-run --config test.toml    # set another [web] port in it
python3 -m unittest discover -s plugin/tests
cd plugin && npm ci && npm run check && npm run check:web && npm run build

scripts/package-plugin.sh      # build the zip into dist/
scripts/install-all.sh         # build and install into the running Decky
scripts/version.sh 1.2.3       # set the version everywhere
```

Pushing a `v1.2.3` tag publishes the zip as a GitHub release.

[SPEC.md](./SPEC.md) describes the behavior, [GLOSSARY.md](./GLOSSARY.md) the
vocabulary, and [docs/adr](./docs/adr) the decisions.

## Origin

This project began as a fork of
[gamescope-led-sync](https://github.com/larry0x/gamescope-led-sync) by
[larry0x](https://github.com/larry0x), who wrote the first bridge from gamescope
to WLED. It has been largely rewritten since, and the original repository is
archived, so it continues here under its own name. The original commits are kept in
the history. larry0x is not involved in this version: please report problems here.

This project is not affiliated with or endorsed by Valve. Steam is a trademark of
Valve Corporation.

## License

Copyright 2026 larry0x, nghaye. [Apache License 2.0](./LICENSE), see also
[NOTICE](./NOTICE).
