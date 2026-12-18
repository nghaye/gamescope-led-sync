// Configuration page. The daemon validates everything and computes the preview
// cells; this file only edits values and draws what it is given.

const $ = (id) => document.getElementById(id);

let state; // GET /api/state
let live = { colors: "", status: {}, calibration: null, trial: null };
let controller = null; // result of the last WLED test
let segments = []; // the layout being edited
let cells = []; // where the daemon places them
let selected = 0;
let dirty = false;
let liveMode = false;
let edited = null; // the last segment changed
let layoutError = null; // { error, fix, no_fix } from the daemon

// ---------------------------------------------------------------- helpers

class ApiError extends Error {
  constructor(status, message, data) {
    super(message);
    this.status = status;
    this.data = data;
  }
}

async function api(path, body) {
  let response;
  try {
    response = await fetch(`/api/${path}`, {
      method: body ? "POST" : "GET",
      headers: body ? { "Content-Type": "application/json" } : {},
      body: body && JSON.stringify(body),
    });
  } catch {
    throw new ApiError(0, "The daemon does not answer. Is it running?");
  }
  const data = await response.json();
  if (response.status === 401 && path !== "login") showLogin();
  if (!response.ok) throw new ApiError(response.status, data.error, data);
  return data;
}

/** Create an element: h("p.hint", { title }, "text", child). */
function h(spec, props = {}, ...children) {
  const [tag, ...classes] = spec.split(".");
  const node = document.createElement(tag);
  node.className = classes.join(" ");
  for (const [key, value] of Object.entries(props)) {
    if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else if (key === "style") node.style.cssText = value;
    else if (key in node && typeof value !== "string") node[key] = value;
    else if (value != null) node.setAttribute(key, value);
  }
  node.append(...children.flat().filter((c) => c != null && c !== false));
  return node;
}

const css = ([r, g, b]) => `rgb(${r} ${g} ${b})`;

/** Send the newest value at most every `delay` ms, one request at a time. */
function throttled(send, delay) {
  let next;
  let running = false;
  return async (value) => {
    next = { value };
    if (running) return;
    running = true;
    while (next) {
      const { value: current } = next;
      next = null;
      await send(current).catch((e) => showError(e.message));
      await new Promise((resolve) => setTimeout(resolve, delay));
    }
    running = false;
  };
}

function showError(message) {
  error = message;
  renderNotices();
}
let error = "";

// ---------------------------------------------------------------- controls

function slider(label, { min, max, step, value, format, track }, change) {
  const output = h("output", {}, format(value));
  const input = h("input", {
    type: "range",
    min: `${min}`,
    max: `${max}`,
    step: `${step}`,
    style: track ? `--track: ${track}` : "",
    oninput: () => {
      output.value = format(input.valueAsNumber);
      change(input.valueAsNumber);
    },
  });
  input.value = value;
  return h("label.field", {}, h("span", {}, label, output), input);
}

function stepper(label, { min, max, step = 1, value }, change) {
  const apply = (v) => {
    const rounded = Math.round(v * 1e4) / 1e4;
    input.value = Math.min(max, Math.max(min, rounded));
    change(input.valueAsNumber);
  };
  const input = h("input", {
    type: "number",
    inputmode: "decimal",
    min: `${min}`,
    max: `${max}`,
    step: "any",
    "aria-label": label,
    oninput: () => Number.isFinite(input.valueAsNumber) && change(input.valueAsNumber),
  });
  input.value = value;
  const button = (sign, name) =>
    h(
      "button",
      {
        type: "button",
        "aria-label": `${name} ${label}`,
        onclick: () => apply((input.valueAsNumber || 0) + (sign === "+" ? step : -step)),
      },
      sign,
    );
  return h(
    "div.field",
    {},
    h("span", {}, label),
    h("div.stepper", {}, button("−", "Decrease"), input, button("+", "Increase")),
  );
}

function choices(label, options, value, change) {
  const buttons = options.map(([key, text, title]) =>
    h(
      "button",
      {
        type: "button",
        title,
        "aria-label": title,
        "aria-pressed": `${key === value}`,
        onclick: () => {
          for (const [i, b] of buttons.entries()) b.setAttribute("aria-pressed", `${options[i][0] === key}`);
          change(key);
        },
      },
      text,
    ),
  );
  return h("div.choices", { role: "group", "aria-label": label }, buttons);
}

function toggle(label, checked, change) {
  return h(
    "label.switch",
    {},
    h("span", {}, label),
    h("input", { type: "checkbox", role: "switch", checked, onchange: (e) => change(e.target.checked) }),
  );
}

// ---------------------------------------------------------------- state

function adopt(next) {
  state = next;
  if (!dirty) {
    segments = structuredClone(state.config.segment);
    cells = state.cells;
    drawn = null;
    selected = Math.min(selected, Math.max(0, segments.length - 1));
  }
}

const pendingPatch = {};
const flushPatch = throttled(async () => {
  const patch = structuredClone(pendingPatch);
  for (const key of Object.keys(pendingPatch)) delete pendingPatch[key];
  adopt(await api("config", patch));
  error = "";
  renderNotices();
}, 120);

/** Save one setting. Quick successive changes are grouped. */
function patch(section, key, value) {
  state.config[section][key] = value;
  pendingPatch[section] = { ...pendingPatch[section], [key]: value };
  flushPatch();
}

async function testController(host) {
  controller = null;
  try {
    controller = await api("wled/test", { host });
  } catch (e) {
    controller = { error: e.message };
  }
  renderNotices();
}

// ---------------------------------------------------------------- light

function lightPanel() {
  const { light, capture, wled } = state.config;
  const decimal = (v) => v.toFixed(2);
  const percent = (v) => `${Math.round(v * 100)} %`;
  const reach = (v) => (v ? `± ${v} LEDs` : "Off");
  const set = (key) => (v) => patch("light", key, v);
  return [
    h("h2", {}, "Light"),
    slider("Brightness", { min: 0, max: 1, step: 0.01, value: light.brightness, format: percent }, set("brightness")),
    slider("Saturation", { min: 0, max: 3, step: 0.05, value: light.saturation, format: decimal }, set("saturation")),
    slider(
      "Gamma (higher darkens the midtones)",
      { min: 0.5, max: 2.5, step: 0.05, value: light.gamma, format: decimal },
      set("gamma"),
    ),
    slider(
      "Saturation (HDR)",
      { min: 0, max: 3, step: 0.05, value: light.saturation_hdr, format: decimal },
      set("saturation_hdr"),
    ),
    slider(
      "Gamma (HDR)",
      { min: 0.5, max: 2.5, step: 0.05, value: light.gamma_hdr, format: decimal },
      set("gamma_hdr"),
    ),
    slider(
      "Smoothness (higher reacts more slowly)",
      { min: 0, max: 0.95, step: 0.05, value: light.smoothness, format: percent },
      set("smoothness"),
    ),
    slider(
      "Diffusion (higher blends neighboring LEDs)",
      { min: 0, max: 10, step: 0.5, value: light.diffusion, format: reach },
      set("diffusion"),
    ),
    toggle("Start capturing at boot", !capture.start_paused, (on) => patch("capture", "start_paused", !on)),
    h(
      "details",
      {},
      h("summary", {}, "Advanced"),
      h(
        "div.stack",
        {},
        h(
          "label.field",
          {},
          h("span", {}, "Without a game session"),
          h(
            "select",
            { onchange: (e) => patch("capture", "idle", e.target.value) },
            [
              ["preset", "Give the strip back to WLED"],
              ["keep-last", "Keep the last colors"],
              ["black", "Turn the strip off"],
            ].map(([value, text]) => h("option", { value, selected: value === capture.idle }, text)),
          ),
        ),
        h(
          "div.pair",
          {},
          stepper("Updates per second", { min: 1, max: 120, step: 5, value: capture.fps }, (v) =>
            patch("capture", "fps", v),
          ),
          stepper("Image height (px)", { min: 60, max: 1080, step: 60, value: capture.sample_height }, (v) =>
            patch("capture", "sample_height", Math.round(v)),
          ),
          stepper("WLED UDP port", { min: 1, max: 65535, value: wled.port }, (v) =>
            patch("wled", "port", Math.round(v)),
          ),
          stepper("WLED timeout (s)", { min: 1, max: 254, value: wled.timeout_s }, (v) =>
            patch("wled", "timeout_s", Math.round(v)),
          ),
        ),
      ),
    ),
  ];
}

// ---------------------------------------------------------------- layout

const pushDraft = throttled(async () => {
  try {
    const index = segments.indexOf(edited);
    cells = (await api("draft", { segments, live: liveMode, edited: index < 0 ? null : index })).cells;
    layoutError = null;
  } catch (e) {
    if (e.status !== 400) throw e;
    layoutError = e.data; // the strip keeps the last valid draft
  }
  drawn = null;
  renderLayoutError();
}, 60);

function changed(segment = edited) {
  edited = segment;
  dirty = true;
  $("savebar").hidden = false;
  pushDraft();
}

function renderLayoutError() {
  const { error: text, fix, no_fix } = layoutError ?? {};
  const message = $("savebar").querySelector("p");
  message.className = text ? "error" : "";
  message.textContent = !text
    ? "The layout has unsaved changes."
    : `${text}.${no_fix ? ` ${no_fix} Fix it by hand.` : ""}`;
  $("save").disabled = Boolean(text);
  const target = fix && segments[fix.segment];
  $("fix").hidden = !target;
  if (target) {
    const last = fix.first_led + fix.leds - 1;
    $("fix").textContent = `Shorten “${target.name}” to LEDs ${fix.first_led}–${last}`;
  }
}

/** Take the missing LEDs from the segment that the edited one overlaps. */
function fixOverlap() {
  const { segment, first_led, leds } = layoutError.fix;
  Object.assign(segments[segment], { first_led, leds });
  $("fix").hidden = true; // until the daemon answers
  changed();
  render();
}

const DIRECTIONS = [
  ["left", "←", "Left"],
  ["right", "→", "Right"],
  ["up", "↑", "Up"],
  ["down", "↓", "Down"],
];

function segmentForm(segment, title) {
  const set = (key, convert = (v) => v) => {
    return (v) => {
      segment[key] = convert(v);
      title();
      changed(segment);
    };
  };
  const axis = (i, label) =>
    stepper(label, { min: 0, max: 1, step: 0.01, value: segment.start[i] }, (v) => {
      segment.start[i] = v;
      changed(segment);
    });
  const corners = [1, 0.5, 0].flatMap((y) =>
    [0, 0.5, 1].map((x) =>
      h("button", {
        type: "button",
        title: `(${x}, ${y})`,
        "aria-label": `Start at ${x}, ${y}`,
        "aria-pressed": `${segment.start[0] === x && segment.start[1] === y}`,
        onclick: () => {
          segment.start = [x, y];
          changed(segment);
          render();
        },
      }),
    ),
  );
  const percent = { min: 1, max: 100 };
  return h(
    "form",
    { onsubmit: (e) => e.preventDefault() },
    toggle("Enabled", segment.enabled, (on) => enable(segment, on)),
    h(
      "label.field",
      {},
      h("span", {}, "Name"),
      h("input", { value: segment.name, maxlength: "40", oninput: (e) => set("name")(e.target.value) }),
    ),
    h(
      "div.pair",
      {},
      stepper("First LED", { min: 0, max: 8191, value: segment.first_led }, set("first_led", Math.round)),
      stepper("Number of LEDs", { min: 1, max: 8192, value: segment.leds }, set("leds", Math.round)),
    ),
    h(
      "div.start",
      {},
      h("div.corners", { role: "group", "aria-label": "Start point" }, corners),
      axis(0, "Start X"),
      axis(1, "Start Y"),
    ),
    h(
      "div.field",
      {},
      h("span", {}, "Direction"),
      choices("Direction", DIRECTIONS, segment.direction, set("direction")),
    ),
    h(
      "div.pair",
      {},
      stepper("Thickness (%)", { ...percent, value: segment.thickness }, set("thickness")),
      stepper("Length (%)", { ...percent, step: 5, value: segment.length }, set("length")),
    ),
    h(
      "button.quiet",
      {
        type: "button",
        onclick: () => {
          segments.splice(segments.indexOf(segment), 1);
          selected = Math.max(0, selected - 1);
          changed(null);
          render();
        },
      },
      "Delete this segment",
    ),
  );
}

function enable(segment, on) {
  segment.enabled = on;
  changed(segment);
  render();
}

function segmentItem(segment, i) {
  const name = h("span.name");
  const range = h("span.range");
  const title = () => {
    name.textContent = segment.name || "Unnamed";
    const leds = `${segment.first_led}–${segment.first_led + segment.leds - 1}`;
    range.textContent = segment.enabled ? leds : `Off · ${leds}`;
  };
  title();
  const open = i === selected;
  return h(
    `li.segment${segment.enabled ? "" : ".off"}`,
    {},
    h("button.swatch", {
      type: "button",
      role: "switch",
      title: segment.enabled ? "Disable this segment" : "Enable this segment",
      "aria-label": `Enable ${segment.name}`,
      "aria-checked": `${segment.enabled}`,
      style: `--color: ${css(identifyColor(i))}`,
      onclick: () => {
        enable(segment, !segment.enabled);
        document.querySelectorAll(".swatch")[i].focus(); // the list was drawn again
      },
    }),
    h(
      "button.title",
      { type: "button", "aria-expanded": `${open}`, onclick: () => select(open ? -1 : i) },
      name,
      range,
    ),
    open && segmentForm(segment, title),
  );
}

// Same order as the daemon, which sends the colors with the cells.
const identifyColor = (i) => cells[i]?.color ?? [120, 120, 120];

function select(i) {
  selected = i;
  drawn = null;
  render();
}

function addSegment() {
  const end = Math.max(0, ...segments.map((s) => s.first_led + s.leds));
  const left = (controller?.leds ?? 0) - end;
  let n = segments.length + 1;
  while (segments.some((s) => s.name === `Segment ${n}`)) n++;
  segments.push({
    name: `Segment ${n}`,
    enabled: true,
    first_led: end,
    leds: left > 0 ? left : 30,
    start: [0, 0],
    direction: "right",
    thickness: 8,
    length: 100,
  });
  selected = segments.length - 1;
  changed(segments[selected]);
  render();
}

function layoutPanel() {
  return [
    h("h2", {}, "Layout"),
    h(
      "p.hint",
      {},
      "Each segment is a run of LEDs placed on the screen, seen from the front. (0, 0) is the bottom left corner, (1, 1) the top right.",
    ),
    choices(
      "Colors on the strip",
      [
        ["identify", "Identify segments", "One color per segment, first LED white"],
        ["live", "Live image", "The colors of the screen"],
      ],
      liveMode ? "live" : "identify",
      (mode) => {
        liveMode = mode === "live";
        pushDraft();
      },
    ),
    h("ul.segments", {}, segments.map(segmentItem)),
    h("button", { type: "button", onclick: addSegment }, "Add a segment"),
  ];
}

async function saveLayout() {
  try {
    dirty = false;
    adopt(await api("config", { segment: segments }));
    $("savebar").hidden = true;
    drawn = null;
    if (tab() === "layout") pushDraft();
    render();
  } catch (e) {
    dirty = true;
    showError(e.message);
  }
}

function discardLayout() {
  dirty = false;
  layoutError = null;
  adopt(state);
  $("savebar").hidden = true;
  if (tab() === "layout") pushDraft();
  else closeDraft();
  drawn = null;
  render();
}

const closeDraft = () => api("draft/close", {}).catch(() => {});

// ---------------------------------------------------------------- calibration

const calibrate = (action, body = {}) =>
  api(`calibration/${action}`, body).then((c) => {
    live.calibration = c.steps ? c : null;
    render();
    return c;
  });

const act = (action, body) => () => calibrate(action, body).catch((e) => showError(e.message));
const sendAdjust = throttled((rgb) => api("calibration/adjust", { rgb }), 50);

function calibrationPanel() {
  const c = live.calibration;
  if (!c) return live.trial ? trialPanel() : calibrationIntro();
  return c.review ? calibrationReview(c) : calibrationStep(c);
}

function calibrationIntro() {
  return [
    h("h2", {}, "Calibration"),
    h(
      "p",
      {},
      "The TV shows 20 colors one by one while the whole strip lights up in the same color. For each one, move the sliders until the strip matches the TV.",
    ),
    h(
      "p.hint",
      {},
      "Turn the room lights down and let the strip and the TV warm up for a few minutes. Saturation and gamma, SDR and HDR, return to 1 when you save the result.",
    ),
    h("button.primary", { type: "button", onclick: act("start") }, "Start the calibration"),
    h("h2", {}, "Try it on a game"),
    h("p.hint", {}, "Shows a screenshot of the console full screen on the TV while the strip follows it."),
    trialImages(),
    ...savedCorrection(),
  ];
}

async function showTrial(image) {
  try {
    await api(image ? "trial" : "trial/close", { image });
    live.trial = image;
    drawn = null;
    render();
  } catch (e) {
    showError(e.message);
  }
}

let folder = null; // GET /api/folder: the screenshots and the folders next to them
let browsing = false;

/** Without a path, the folder chosen last time. */
async function openFolder(path) {
  try {
    folder = await api(path ? `folder?path=${encodeURIComponent(path)}` : "folder");
    if (path && folder.images.length) patch("trial", "folder", folder.path);
    if (tab() === "calibration" && !live.calibration) render();
  } catch (e) {
    showError(e.message);
  }
}

function folderChooser() {
  const { path, parent, folders, images } = folder;
  const go = (text, to) => h("button", { type: "button", onclick: () => openFolder(to) }, text);
  return h(
    "details",
    {
      open: browsing || !images.length,
      ontoggle: (e) => {
        browsing = e.target.open;
      },
    },
    h("summary", {}, `Folder: ${path}`),
    h("div.folders", {}, parent && go("↑ Parent folder", parent), ...folders.map((n) => go(n, `${path}/${n}`))),
  );
}

function trialImages() {
  if (!folder) return null;
  const { path, images } = folder;
  return h(
    "div.stack",
    {},
    folderChooser(),
    !images.length && h("p.hint", {}, "No image here. Choose a folder of the console that contains screenshots."),
    h(
      "div.images",
      { role: "group", "aria-label": "Screenshots" },
      images.map((name) => {
        const image = `${path}/${name}`;
        return h(
          "button",
          { type: "button", "aria-pressed": `${image === live.trial}`, onclick: () => showTrial(image) },
          // ponytail: full-size files as thumbnails, only fetched when scrolled to
          h("img", { loading: "lazy", src: `api/folder/image?path=${encodeURIComponent(image)}`, alt: "" }),
          h("span", {}, name.replace(/\.[^.]+$/, "")),
        );
      }),
    ),
  );
}

const correctionToggle = () =>
  toggle("Use the correction", state.config.correction.enabled, (on) => patch("correction", "enabled", on));

function trialPanel() {
  return [
    h("h2", {}, "Try it on a game"),
    trialImages(),
    state.calibrated ? correctionToggle() : h("p.hint", {}, "No calibration saved yet: there is nothing to compare."),
    h(
      "p.hint",
      {},
      `The image stays on the TV while you adjust the Light tab. Open ${state.url}/screen in a browser on the TV if it does not appear by itself.`,
    ),
    h("div.row", {}, h("button.primary", { type: "button", onclick: () => showTrial(null) }, "Close the image")),
  ];
}

function savedCorrection() {
  if (!state.calibrated) return [h("h2", {}, "Saved calibration"), h("p.hint", {}, "No calibration saved yet.")];
  const { saved_at, matrix, gamma } = state.config.correction;
  const date = saved_at && new Date(saved_at * 1000).toLocaleString([], { dateStyle: "long", timeStyle: "short" });
  const head = (scope, text) => h("th", { scope }, text);
  return [
    h("h2", {}, "Saved calibration"),
    h("p", {}, date ? `Saved on ${date}.` : "Saved on an unknown date, by a version that did not record it."),
    correctionToggle(),
    h(
      "table",
      {},
      h(
        "caption.hint",
        {},
        "Each row is a color of the strip: how much it takes from the red, green and blue of the screen, then its gamma. Without correction, the diagonal and the gammas are 1 and the rest is 0.",
      ),
      h(
        "thead",
        {},
        h(
          "tr",
          {},
          ["Strip", "Red", "Green", "Blue", "Gamma"].map((text) => head("col", text)),
        ),
      ),
      h(
        "tbody",
        {},
        ["Red", "Green", "Blue"].map((name, i) =>
          h(
            "tr",
            {},
            head("row", name),
            [...matrix[i], gamma[i]].map((v) => h("td", {}, v.toFixed(3))),
          ),
        ),
      ),
    ),
  ];
}

function palette(c) {
  return h(
    "div.palette",
    { role: "group", "aria-label": "Colors" },
    c.steps.map((s, i) =>
      h(`button${s.done || c.review ? "" : ".todo"}`, {
        type: "button",
        title: s.name,
        "aria-label": s.name,
        "aria-current": i === c.current ? "step" : null,
        style: `--color: ${css(s.rgb)}`,
        onclick: act("go", { step: i, keep: c.steps[c.current].done }),
      }),
    ),
  );
}

function calibrationStep(c) {
  const rgb = [...c.adjusted];
  const last = c.steps.length - 1;
  const channel = (i, label, color) =>
    slider(
      label,
      { min: 0, max: 255, step: 1, value: rgb[i], format: String, track: `linear-gradient(90deg, #111, ${color})` },
      (v) => {
        rgb[i] = v;
        sendAdjust([...rgb]);
      },
    );
  // The last slider position must arrive before leaving the color.
  const leave = (keep, step) => async () => {
    try {
      await api("calibration/adjust", { rgb });
      if (step > last) await calibrate("review", { keep });
      else await calibrate("go", { step, keep });
    } catch (e) {
      showError(e.message);
    }
  };
  const done = c.steps.filter((s) => s.done).length;
  return [
    h("h2", {}, `${c.name} (${c.current + 1} of ${c.steps.length})`),
    h("div.reference", { style: `--color: ${css(c.screen)}` }),
    h("p.hint", { id: "measured" }, measuredText(c)),
    channel(0, "Red", "#f00"),
    channel(1, "Green", "#0f0"),
    channel(2, "Blue", "#00f"),
    h(
      "div.row",
      {},
      h("button.primary", { type: "button", onclick: leave(true, c.current + 1) }, "It matches"),
      h("button", { type: "button", onclick: leave(false, c.current + 1) }, "Skip"),
      h("button", { type: "button", onclick: () => calibrate("adjust", { rgb: c.screen }) }, "Reset"),
    ),
    palette(c),
    h(
      "div.row",
      {},
      h(
        "button",
        { type: "button", disabled: done < 6, onclick: leave(c.steps[c.current].done, last + 1) },
        "Finish now",
      ),
      h("button.quiet", { type: "button", onclick: act("cancel") }, "Cancel"),
      done < 6 && h("span.hint", {}, "At least 6 colors are needed."),
    ),
  ];
}

const measuredText = (c) =>
  c.measured
    ? "The TV shows this color."
    : `The color is not visible on the TV. Open ${state.url}/screen in a browser on the TV if it does not appear by itself.`;

function calibrationReview(c) {
  const { corrected, nominal } = c.review;
  return [
    h("h2", {}, "Compare the result"),
    h("p", {}, "Pick a color and compare the strip with the TV, with and without the correction."),
    choices(
      "Strip",
      [
        [false, "Without correction"],
        [true, "With correction"],
      ],
      corrected,
      (v) => calibrate("compare", { corrected: v }),
    ),
    palette(c),
    nominal > 0 &&
      h(
        "p.hint",
        {},
        `Colors not measured on the TV: ${nominal}. Their theoretical value was used, which is less accurate in HDR.`,
      ),
    h(
      "div.row",
      {},
      h("button.primary", { type: "button", onclick: saveCalibration }, "Save the correction"),
      h("button", { type: "button", onclick: act("back") }, "Back to the colors"),
      h("button.quiet", { type: "button", onclick: act("cancel") }, "Cancel"),
    ),
  ];
}

async function saveCalibration() {
  try {
    adopt(await api("calibration/save", {}));
    live.calibration = null;
    render();
  } catch (e) {
    showError(e.message);
  }
}

// ---------------------------------------------------------------- controller

function controllerPanel() {
  const result = h("p", { role: "status" });
  const host = h("input", {
    name: "host",
    value: state.config.wled.host ?? "",
    placeholder: "192.168.1.50 or wled.local",
    autocapitalize: "off",
    spellcheck: false,
    required: true,
  });
  const describe = () => {
    result.className = controller?.error ? "error" : "good";
    if (controller?.error) result.textContent = controller.error;
    else if (controller)
      result.textContent = `Connected to ${controller.name}: ${controller.leds} LEDs, WLED ${controller.version}.`;
  };
  describe();
  const connect = async (e) => {
    e.preventDefault();
    result.className = "hint";
    result.textContent = "Connecting…";
    patch("wled", "host", host.value.trim());
    await testController(host.value.trim());
    describe();
  };
  const password = h("input", { type: "password", autocomplete: "new-password", required: true });
  const setPassword = async (value) => {
    try {
      await api("password", { password: value });
      adopt(await api("state"));
      render();
    } catch (e) {
      showError(e.message);
    }
  };
  return [
    h("h2", {}, "Controller"),
    h(
      "form.stack",
      { onsubmit: connect },
      h("label.field", {}, h("span", {}, "WLED address"), host),
      h("div.row", {}, h("button.primary", {}, "Save and test")),
      result,
    ),
    h("h2", {}, "Password"),
    h(
      "p.hint",
      {},
      state.has_password
        ? "Other devices need the password to open this page."
        : "Optional. Without it, anyone on your network can open this page.",
    ),
    h(
      "form.stack",
      {
        onsubmit: (e) => {
          e.preventDefault();
          setPassword(password.value);
        },
      },
      h("label.field", {}, h("span", {}, "New password"), password),
      h(
        "div.row",
        {},
        h("button", {}, state.has_password ? "Change the password" : "Set the password"),
        state.has_password &&
          h("button.quiet", { type: "button", onclick: () => setPassword("") }, "Remove the password"),
      ),
    ),
    h("p.hint", {}, `Version ${state.version}`),
  ];
}

// ---------------------------------------------------------------- page

const PANELS = {
  light: lightPanel,
  layout: layoutPanel,
  calibration: calibrationPanel,
  controller: controllerPanel,
};

const tab = () => {
  const name = location.hash.slice(1);
  return name in PANELS ? name : state.config.wled.host ? "light" : "controller";
};

/** Whether the preview shows the captured image, with the LEDs around the TV. */
const around = () => tab() === "light" || (tab() === "calibration" && live.trial != null);

function render() {
  const current = tab();
  for (const a of $("tabs").children) {
    if (a.hash === `#${current}`) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  }
  $("screen").classList.toggle("around", around());
  $("app").classList.toggle("calibrating", current === "calibration" && live.calibration != null);
  const panel = $("panel");
  panel.className = "stack";
  panel.replaceChildren(...PANELS[current]().filter(Boolean));
  renderLayoutError();
}

function notice(text, button) {
  return h("div.notice", {}, h("p", {}, text), button);
}

function renderNotices() {
  const assigned = Math.max(0, ...segments.map((s) => s.first_led + s.leds));
  const list = [];
  if (error) {
    list.push(notice(error, h("button", { onclick: () => showError("") }, "Dismiss")));
  }
  if (state.config_error) {
    list.push(
      notice(
        `The config file is not valid, so it is ignored: ${state.config_error} Saving any setting here replaces it and keeps the old one as config.toml.bak.`,
      ),
    );
  }
  if (controller?.main_segment_only || controller?.realtime === false) {
    list.push(
      notice(
        controller.realtime === false
          ? "WLED refuses realtime colors, so the strip cannot follow the screen."
          : "WLED only lets this page drive its main segment. The LEDs beyond it stay dark.",
        h(
          "button",
          {
            onclick: async (e) => {
              e.target.disabled = true;
              const { host } = state.config.wled;
              try {
                await api("wled/fix", { host });
                await testController(host);
              } catch (err) {
                showError(err.message);
              }
            },
          },
          "Fix it in WLED",
        ),
      ),
    );
  }
  if (controller?.leds && assigned > controller.leds) {
    list.push(
      notice(`The layout uses ${assigned} LEDs but WLED only has ${controller.leds}. Check the LED settings in WLED.`),
    );
  }
  $("notices").replaceChildren(...list);
}

function renderStatus() {
  const { paused, capture, fps, hdr, sending, wled_error } = live.status;
  const parts = [];
  if (paused) parts.push("Capture paused");
  else
    parts.push(capture === "running" ? `Capturing ${hdr ? "HDR" : "SDR"}, ${fps} fps` : "Waiting for a game session");
  if (wled_error) parts.push(wled_error);
  else if (!state.config.wled.host) parts.push("no controller yet");
  else parts.push(sending ? "strip on" : "strip left to WLED");
  const text = parts.join(", ");
  if ($("status").textContent !== text) $("status").textContent = text;
  $("capture").checked = !paused;
}

// ---------------------------------------------------------------- preview

const color = (led) => (led * 6 < live.colors.length ? `#${live.colors.slice(led * 6, led * 6 + 6)}` : "#1c1c1c");
let drawn = null; // the colors on the canvas, null to draw again
let image = null; // what the capture sees, if the preview shows it
let imageNumber = null;
let imageLoading = false;
let imageAt = 0;
const IMAGE_DELAY = 250; // ms: 4 images per second at most

/** Fetch the captured image if it changed and someone is looking at it. */
async function refreshImage() {
  if (!around() || document.hidden || imageLoading || live.image === imageNumber) return;
  const number = live.image;
  if (number !== null && performance.now() - imageAt < IMAGE_DELAY) return;
  let next = null;
  if (number !== null) {
    imageLoading = true;
    imageAt = performance.now();
    next = new Image();
    next.src = `api/image?${number}`;
    // The capture may stop in between: the next poll tells.
    const loaded = await next.decode().then(
      () => true,
      () => false,
    );
    imageLoading = false;
    if (!loaded) return;
  }
  image = next;
  imageNumber = number;
  drawn = null;
}

function emptyText() {
  if (!cells.length) return "No LED segments yet. Add them in Layout.";
  if (!around() || image) return "";
  return { off: "The capture is paused.", waiting: "Waiting for a game session." }[live.status.capture] ?? "";
}

function fit(canvas) {
  const scale = window.devicePixelRatio || 1;
  const width = Math.round(canvas.clientWidth * scale);
  const height = Math.round(canvas.clientHeight * scale);
  if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width;
    canvas.height = height;
    drawn = null;
  }
  return [width, height, scale];
}

/** Several segments may read the same area: lit ones cover disabled ones, and the selected one is on top. */
function drawingOrder() {
  const order = [...cells.keys()].sort((a, b) => cells[a].enabled - cells[b].enabled);
  if (tab() !== "layout" || !cells[selected]) return order;
  return [...order.filter((i) => i !== selected), selected];
}

/** The edge of the TV a segment runs along. */
function edge({ direction, cells: [[x, y, w, h]] }) {
  if (direction === "left" || direction === "right") return y + h / 2 < 0.5 ? "bottom" : "top";
  return x + w / 2 < 0.5 ? "left" : "right";
}

/**
 * Where everything goes on the canvas, as [x, y, width, height] shares of it
 * from the top left: the TV, and the cells of each segment. They are inside the
 * TV, where they read the image, or around it with the captured image. There, segments
 * that share a part of an edge are stacked outwards, in the order of the layout.
 */
function place() {
  if (!around()) {
    return { tv: [0, 0, 1, 1], leds: cells.map((s) => s.cells.map(([x, y, w, h]) => [x, 1 - y - h, w, h])) };
  }
  const taken = { top: [], bottom: [], left: [], right: [] };
  const lanes = cells.map((segment) => {
    const side = edge(segment);
    const [x0, y0, x1, y1] = bounds(segment.cells);
    const [from, to] = side === "top" || side === "bottom" ? [x0, x1] : [y0, y1];
    const free = (lane) => lane.every(([a, b]) => to <= a + 1e-6 || from >= b - 1e-6);
    let lane = taken[side].findIndex(free);
    if (lane < 0) lane = taken[side].push([]) - 1;
    taken[side][lane].push([from, to]);
    return [side, lane];
  });

  const { clientWidth: width, clientHeight: height } = $("screen");
  const pitch = Math.max(8, width * 0.024);
  const thick = pitch * 0.75;
  const margin = pitch * Math.max(1, ...Object.values(taken).map((t) => t.length));
  const aspect = image ? image.naturalWidth / image.naturalHeight : 16 / 9;
  const w = Math.min(width - 2 * margin, (height - 2 * margin) * aspect);
  const h = w / aspect;
  const left = (width - w) / 2;
  const top = (height - h) / 2;
  const share = ([x, y, rw, rh]) => [x / width, y / height, rw / width, rh / height];
  const leds = cells.map((segment, i) => {
    const [side, lane] = lanes[i];
    const near = pitch * (lane + 1) - thick; // gap between the TV and the LEDs
    return segment.cells.map(([cx, cy, cw, ch]) => {
      const x = left + cx * w;
      const y = top + (1 - cy - ch) * h;
      if (side === "top") return share([x, top - near - thick, cw * w, thick]);
      if (side === "bottom") return share([x, top + h + near, cw * w, thick]);
      if (side === "left") return share([left - near - thick, y, thick, ch * h]);
      return share([left + w + near, y, thick, ch * h]);
    });
  });
  return { tv: share([left, top, w, h]), leds };
}

function draw() {
  const [w, h, scale] = fit($("screen"));
  const [sw, sh] = fit($("strip"));
  const empty = emptyText();
  $("empty").hidden = !empty;
  if ($("empty").textContent !== empty) $("empty").textContent = empty;
  if (drawn === live.colors) return;
  drawn = live.colors;

  const ctx = $("screen").getContext("2d");
  ctx.clearRect(0, 0, w, h);
  const { tv, leds } = place();
  const tvRect = [tv[0] * w, tv[1] * h, tv[2] * w, tv[3] * h];
  ctx.fillStyle = "#080808";
  ctx.fillRect(...tvRect);
  if (around() && image) ctx.drawImage(image, ...tvRect);
  const glow = $("glow").getContext("2d");
  glow.clearRect(0, 0, 160, 90);
  for (const i of drawingOrder()) {
    const segment = cells[i];
    for (const [n, [x, y, cw, ch]] of leds[i].entries()) {
      const fill = color(segment.first_led + n);
      const rect = [x * w, y * h, cw * w, ch * h];
      ctx.fillStyle = fill;
      ctx.fillRect(...rect);
      if (cw * w > 4 * scale && ch * h > 4 * scale) {
        ctx.strokeStyle = "rgb(0 0 0 / 0.35)";
        ctx.lineWidth = 1;
        ctx.strokeRect(...rect);
      }
      glow.fillStyle = fill;
      glow.fillRect(x * 160, y * 90, cw * 160, ch * 90);
    }
  }
  if (tab() === "layout" && cells[selected]) {
    const [x0, y0, x1, y1] = bounds(leds[selected]);
    ctx.strokeStyle = "#fff";
    ctx.lineWidth = 2 * scale;
    ctx.setLineDash([6 * scale, 4 * scale]);
    ctx.strokeRect(x0 * w + scale, y0 * h + scale, (x1 - x0) * w - 2 * scale, (y1 - y0) * h - 2 * scale);
    ctx.setLineDash([]);
  }

  const strip = $("strip").getContext("2d");
  strip.clearRect(0, 0, sw, sh);
  const total = stripLength();
  for (const segment of cells) {
    for (let n = 0; n < segment.leds; n++) {
      const led = segment.first_led + n;
      strip.fillStyle = color(led);
      strip.fillRect((led / total) * sw, 0, sw / total + 0.5, sh);
    }
    strip.fillStyle = "#080808";
    strip.fillRect((segment.first_led / total) * sw - scale, 0, 2 * scale, sh);
  }
}

const stripLength = () => Math.max(1, controller?.leds ?? 0, ...cells.map((s) => s.first_led + s.leds));

function bounds(rects) {
  const xs = rects.flatMap(([x, , w]) => [x, x + w]);
  const ys = rects.flatMap(([, y, , h]) => [y, y + h]);
  return [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
}

/** Indexes of the segments under the pointer, in either canvas. */
function segmentsAt(event) {
  const box = event.target.getBoundingClientRect();
  const x = (event.clientX - box.left) / box.width;
  const y = (event.clientY - box.top) / box.height;
  const { leds } = place();
  const hit =
    event.target.id === "strip"
      ? (s) => {
          const led = Math.floor(x * stripLength());
          return led >= s.first_led && led < s.first_led + s.leds;
        }
      : (_, i) => {
          const [x0, y0, x1, y1] = bounds(leds[i]);
          return x >= x0 && x <= x1 && y >= y0 && y <= y1;
        };
  return cells.flatMap((s, i) => (hit(s, i) ? [i] : []));
}

function setupPreview() {
  const tooltip = $("tooltip");
  for (const canvas of [$("screen"), $("strip")]) {
    canvas.addEventListener("pointermove", (e) => {
      const text = segmentsAt(e)
        .map((i) => `${cells[i].name}: LEDs ${cells[i].first_led} to ${cells[i].first_led + cells[i].leds - 1}`)
        .join("\n");
      tooltip.hidden = !text;
      tooltip.textContent = text;
      tooltip.style.left = `${Math.min(e.clientX + 14, innerWidth - 270)}px`;
      tooltip.style.top = `${e.clientY + 18}px`;
    });
    canvas.addEventListener("pointerleave", () => {
      tooltip.hidden = true;
    });
    // Clicking again goes through the segments that share the same place.
    canvas.addEventListener("click", (e) => {
      const hits = segmentsAt(e);
      if (!hits.length) return;
      const next = hits[(hits.indexOf(selected) + 1) % hits.length];
      if (tab() === "layout") select(next);
    });
  }
}

// ---------------------------------------------------------------- loop

let wasTab;

/** The editor shows its draft on the strip as long as it is open or unsaved. */
function tabChanged() {
  const now = tab();
  if (now === "layout" && wasTab !== "layout") pushDraft();
  if (now === "calibration" && wasTab !== "calibration") openFolder();
  if (wasTab === "layout" && now !== "layout" && !dirty) closeDraft();
  wasTab = now;
  drawn = null;
  render();
}

async function poll() {
  const editing = tab() === "layout" || dirty;
  const alive = [live.calibration ? "calibration" : editing && "editor", live.trial && "trial"].filter(Boolean);
  try {
    const { calibration: before, trial } = live;
    live = await api(`live?${alive.join("&")}`);
    // The draft expires when the page sleeps in the background.
    if (editing && !live.draft && !live.calibration) pushDraft();
    if (live.revision !== state.revision && !Object.keys(pendingPatch).length) {
      adopt(await api("state"));
      if (!document.activeElement?.matches("input, select")) render();
      renderNotices();
    }
    const c = live.calibration;
    if (!before !== !c) {
      if (c && tab() !== "calibration") location.hash = "calibration";
      render();
    }
    // Closed with B on the TV, or started from another page.
    if (trial !== live.trial) {
      drawn = null;
      if (tab() === "calibration") render();
    }
    if (c && $("measured")) $("measured").textContent = measuredText(c);
    if (error === OFFLINE) showError("");
    renderStatus();
    refreshImage(); // not awaited: the colors do not wait for the image
    draw();
  } catch (e) {
    if (e.status === 401) return;
    if (error !== e.message) showError(e.message);
    await new Promise((resolve) => setTimeout(resolve, 1500));
  }
  setTimeout(poll, 100);
}
const OFFLINE = "The daemon does not answer. Is it running?";

function showLogin() {
  $("app").hidden = true;
  $("login").hidden = false;
  $("login").elements.password.focus();
}

async function start() {
  adopt(await api("state"));
  $("login").hidden = true;
  $("app").hidden = false;
  wasTab = undefined;
  if (state.config.wled.host) {
    testController(state.config.wled.host).then(() => {
      if (tab() === "controller") render();
    });
  }
  renderNotices();
  tabChanged();
  poll();
}

$("login").addEventListener("submit", async (e) => {
  e.preventDefault();
  const form = e.target;
  try {
    await api("login", { password: form.elements.password.value });
    form.reset();
    form.querySelector(".error").textContent = "";
    await start();
  } catch (err) {
    form.querySelector(".error").textContent = err.message;
  }
});
$("capture").addEventListener("change", (e) =>
  api("capture", { paused: !e.target.checked }).catch((err) => showError(err.message)),
);
$("save").addEventListener("click", saveLayout);
$("fix").addEventListener("click", fixOverlap);
$("discard").addEventListener("click", discardLayout);
addEventListener("hashchange", tabChanged);
addEventListener("beforeunload", (e) => {
  if (dirty) e.preventDefault();
});
setupPreview();
start().catch((e) => {
  if (e.status !== 401) document.body.prepend(h("p.error", {}, e.message));
});
