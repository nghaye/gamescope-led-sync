# steam-ambient-sync

Ambient lighting for gamescope sessions: the colors of the screen are extended
onto an addressable LED strip driven by a WLED controller.

## Language

### Strip and layout

**Strip**:
All the LEDs driven by the WLED controller, numbered from 0 in one sequence,
wherever they physically sit (TV, speakers, furniture).
_Avoid_: ribbon, chain, loop

**Segment**:
A named run of consecutive LEDs of the strip, placed on the screen by a start
point, a direction, a length and a thickness.
_Avoid_: edge, side, zone

**WLED segment**:
WLED's own division of the strip, configured in WLED. Unrelated to a segment.
_Avoid_: segment (unqualified)

**Layout**:
The complete set of segments.
_Avoid_: geometry, mapping

**Start point**:
The screen position of a segment's first LED, from (0, 0) at the bottom left
to (1, 1) at the top right, viewed from the front.
_Avoid_: origin, offset

**Length**:
The share of the distance from the start point to the screen limit, along the
direction, that a segment covers.

**Thickness**:
The depth of screen a segment reads, as a share of the screen height whatever
the direction.
_Avoid_: band, width

**Disabled segment**:
A segment whose LEDs stay off. It keeps its place in the layout and its LEDs.
_Avoid_: hidden, inactive

**Unassigned LED**:
An LED that belongs to no segment. It stays black.
_Avoid_: extra LED, gap

**Content**:
The part of the captured image inside the black bars. Segments are placed on it.
_Avoid_: active area, crop

### Editing

**Draft**:
A layout being edited: visible on the preview and the strip, but not saved.

**Identify mode**:
Showing each segment in its own fixed color, with its first LED in white.
_Avoid_: test pattern, strip preview

**Live mode**:
Showing the colors read from the screen.

### Color

**Capture**:
Reading the gamescope image to color the strip. It is either running or paused.
_Avoid_: sync, streaming

**Light settings**:
The adjustments made to taste: brightness, saturation, gamma, smoothness and
diffusion. Saturation and gamma have a second value for HDR content.
_Avoid_: image settings, color calibration

**Smoothness**:
How gradually the strip follows the screen. Higher is slower.
_Avoid_: smooth, smoothing factor

**Diffusion**:
How far the color of an LED spreads to its neighbors along the strip. Smoothness
blends colors over time, diffusion over space.
_Avoid_: blur, spread

**Calibration**:
The guided procedure that compares reference colors on the screen with the
strip and produces a correction.
_Avoid_: white balance

**Correction**:
The result of a calibration, which compensates for the strip's own color
response. It can be switched on and off.
_Avoid_: calibration factor, gains

**Trial**:
Showing a screenshot full screen on the TV to judge the strip on it, with
or without the correction.
_Avoid_: preview, demo

### Parts

**Daemon**:
The background program that captures the screen, drives the strip and serves the
configuration page.
_Avoid_: service, binary

**Configuration page**:
The web page where everything is configured.
_Avoid_: web UI, dashboard

**Plugin**:
The Decky Loader extension: status, quick controls and the link to the
configuration page.
