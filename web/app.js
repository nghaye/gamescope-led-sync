// Configuration page. The daemon validates everything and computes the preview
// cells; this file only edits values and draws what it is given.

const $ = (id) => document.getElementById(id);

let state; // GET /api/state
let live = { colors: "", status: {}, calibration: null };
let controller = null; // result of the last WLED test
let segments = []; // the layout being edited
let cells = []; // where the daemon places them
let selected = 0;
let dirty = false;
let liveMode = false;
let layoutError = "";

// ---------------------------------------------------------------- helpers

class ApiError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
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
  if (!response.ok) throw new ApiError(response.status, data.error);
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
      "Smoothness (higher reacts more slowly)",
      { min: 0, max: 0.95, step: 0.05, value: light.smoothness, format: percent },
      set("smoothness"),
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
    cells = (await api("draft", { segments, live: liveMode })).cells;
    layoutError = "";
  } catch (e) {
    if (e.status !== 400) throw e;
    layoutError = e.message; // the strip keeps the last valid draft
  }
  drawn = "";
  renderLayoutError();
}, 60);

function changed() {
  dirty = true;
  $("savebar").hidden = false;
  pushDraft();
}

function renderLayoutError() {
  const node = $("layout-error");
  if (node) node.textContent = layoutError;
  $("save").disabled = layoutError !== "";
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
      changed();
    };
  };
  const axis = (i, label) =>
    stepper(label, { min: 0, max: 1, step: 0.01, value: segment.start[i] }, (v) => {
      segment.start[i] = v;
      changed();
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
          changed();
          render();
        },
      }),
    ),
  );
  const percent = { min: 1, max: 100 };
  return h(
    "form",
    { onsubmit: (e) => e.preventDefault() },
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
          changed();
          render();
        },
      },
      "Delete this segment",
    ),
  );
}

function segmentItem(segment, i) {
  const name = h("span.name");
  const range = h("span.range");
  const title = () => {
    name.textContent = segment.name || "Unnamed";
    range.textContent = `${segment.first_led}–${segment.first_led + segment.leds - 1}`;
  };
  title();
  const open = i === selected;
  return h(
    "li.segment",
    {},
    h(
      "button",
      { type: "button", "aria-expanded": `${open}`, onclick: () => select(open ? -1 : i) },
      h("span.swatch", { style: `--color: ${css(identifyColor(i))}` }),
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
  drawn = "";
  render();
}

function addSegment() {
  const end = Math.max(0, ...segments.map((s) => s.first_led + s.leds));
  const left = (controller?.leds ?? 0) - end;
  let n = segments.length + 1;
  while (segments.some((s) => s.name === `Segment ${n}`)) n++;
  segments.push({
    name: `Segment ${n}`,
    first_led: end,
    leds: left > 0 ? left : 30,
    start: [0, 0],
    direction: "right",
    thickness: 8,
    length: 100,
  });
  selected = segments.length - 1;
  changed();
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
    h("p.error", { id: "layout-error", role: "alert" }, layoutError),
    h("ul.segments", {}, segments.map(segmentItem)),
    h("button", { type: "button", onclick: addSegment }, "Add a segment"),
  ];
}

async function saveLayout() {
  try {
    dirty = false;
    adopt(await api("config", { segment: segments }));
    $("savebar").hidden = true;
    drawn = "";
    if (tab() === "layout") pushDraft();
    render();
  } catch (e) {
    dirty = true;
    showError(e.message);
  }
}

function discardLayout() {
  dirty = false;
  layoutError = "";
  adopt(state);
  $("savebar").hidden = true;
  if (tab() === "layout") pushDraft();
  else closeDraft();
  drawn = "";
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
  if (!c) return calibrationIntro();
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
      "Turn the room lights down and let the strip and the TV warm up for a few minutes. Saturation and gamma return to 1 when you save the result.",
    ),
    h("button.primary", { type: "button", onclick: act("start") }, "Start the calibration"),
    state.calibrated &&
      toggle("Use the correction", state.config.correction.enabled, (on) => patch("correction", "enabled", on)),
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
    : `The color is not visible on the TV. Open ${location.origin}/screen in a browser on the TV if it does not appear by itself.`;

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

function render() {
  const current = tab();
  for (const a of $("tabs").children) {
    if (a.hash === `#${current}`) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  }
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
  const { paused, capture, fps, sending, wled_error } = live.status;
  const parts = [];
  if (paused) parts.push("Capture paused");
  else parts.push(capture === "running" ? `Capturing, ${fps} fps` : "Waiting for a game session");
  if (wled_error) parts.push(wled_error);
  else if (!state.config.wled.host) parts.push("no controller yet");
  else parts.push(sending ? "strip on" : "strip left to WLED");
  const text = parts.join(", ");
  if ($("status").textContent !== text) $("status").textContent = text;
  $("capture").checked = !paused;
}

// ---------------------------------------------------------------- preview

const color = (led) => (led * 6 < live.colors.length ? `#${live.colors.slice(led * 6, led * 6 + 6)}` : "#1c1c1c");
let drawn = "";

function fit(canvas) {
  const scale = window.devicePixelRatio || 1;
  const width = Math.round(canvas.clientWidth * scale);
  const height = Math.round(canvas.clientHeight * scale);
  if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width;
    canvas.height = height;
    drawn = "";
  }
  return [width, height, scale];
}

/** The selected segment is drawn last: others may read the same area. */
function drawingOrder() {
  const order = [...cells.keys()];
  if (tab() !== "layout" || !cells[selected]) return order;
  return [...order.filter((i) => i !== selected), selected];
}

function draw() {
  const [w, h, scale] = fit($("screen"));
  const [sw, sh] = fit($("strip"));
  if (drawn === live.colors) return;
  drawn = live.colors;
  $("empty").hidden = cells.length > 0;

  const ctx = $("screen").getContext("2d");
  ctx.clearRect(0, 0, w, h);
  const glow = $("glow").getContext("2d");
  glow.clearRect(0, 0, 160, 90);
  for (const i of drawingOrder()) {
    const segment = cells[i];
    for (const [n, [x, y, cw, ch]] of segment.cells.entries()) {
      const fill = color(segment.first_led + n);
      const rect = [x * w, (1 - y - ch) * h, cw * w, ch * h];
      ctx.fillStyle = fill;
      ctx.fillRect(...rect);
      if (cw * w > 4 * scale && ch * h > 4 * scale) {
        ctx.strokeStyle = "rgb(0 0 0 / 0.35)";
        ctx.lineWidth = 1;
        ctx.strokeRect(...rect);
      }
      glow.fillStyle = fill;
      glow.fillRect(x * 160, (1 - y - ch) * 90, cw * 160, ch * 90);
    }
  }
  if (tab() === "layout" && cells[selected]) {
    const [x0, y0, x1, y1] = bounds(cells[selected]);
    ctx.strokeStyle = "#fff";
    ctx.lineWidth = 2 * scale;
    ctx.setLineDash([6 * scale, 4 * scale]);
    ctx.strokeRect(x0 * w + scale, (1 - y1) * h + scale, (x1 - x0) * w - 2 * scale, (y1 - y0) * h - 2 * scale);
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

function bounds(segment) {
  const xs = segment.cells.flatMap(([x, , w]) => [x, x + w]);
  const ys = segment.cells.flatMap(([, y, , h]) => [y, y + h]);
  return [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
}

/** Indexes of the segments under the pointer, in either canvas. */
function segmentsAt(event) {
  const box = event.target.getBoundingClientRect();
  const x = (event.clientX - box.left) / box.width;
  const y = 1 - (event.clientY - box.top) / box.height;
  const hit =
    event.target.id === "strip"
      ? (s) => {
          const led = Math.floor(x * stripLength());
          return led >= s.first_led && led < s.first_led + s.leds;
        }
      : (s) => {
          const [x0, y0, x1, y1] = bounds(s);
          return x >= x0 && x <= x1 && y >= y0 && y <= y1;
        };
  return cells.flatMap((s, i) => (hit(s) ? [i] : []));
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
  if (wasTab === "layout" && now !== "layout" && !dirty) closeDraft();
  wasTab = now;
  drawn = "";
  render();
}

async function poll() {
  const editing = tab() === "layout" || dirty;
  const query = live.calibration ? "?calibration" : editing ? "?editor" : "";
  try {
    const before = live.calibration;
    live = await api(`live${query}`);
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
    if (c && $("measured")) $("measured").textContent = measuredText(c);
    if (error === OFFLINE) showError("");
    renderStatus();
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
$("discard").addEventListener("click", discardLayout);
addEventListener("hashchange", tabChanged);
addEventListener("beforeunload", (e) => {
  if (dirty) e.preventDefault();
});
setupPreview();
start().catch((e) => {
  if (e.status !== 401) document.body.prepend(h("p.error", {}, e.message));
});
