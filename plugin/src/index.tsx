import { addEventListener, callable, definePlugin, removeEventListener, routerHook } from "@decky/api";
import {
  ButtonItem,
  Field,
  Focusable,
  Navigation,
  PanelSection,
  PanelSectionRow,
  SliderField,
  staticClasses,
  ToggleField,
} from "@decky/ui";
import { useEffect, useRef, useState } from "react";
import { FaLightbulb } from "react-icons/fa";

// ------------------------------------------------------------------ backend

interface Light {
  brightness: number;
  saturation: number;
  gamma: number;
  saturation_hdr: number;
  gamma_hdr: number;
  smoothness: number;
  diffusion: number;
}

interface State {
  url: string;
  revision: number;
  config: { light: Light; capture: { start_paused: boolean }; wled: { host?: string | null } };
  config_error: string | null;
}

interface Live {
  revision: number;
  status: { paused: boolean; capture: string; fps: number; hdr: boolean; sending: boolean; wled_error: string | null };
}

/** What the TV has to show full screen. */
type Screen = { color: [number, number, number] } | { image: string; port: number } | null;

const call = callable<[path: string, body?: object], { data?: unknown; error?: string; down?: boolean }>("api");
const getQr = callable<[], string | null>("qr");
const repair = callable<[], string | null>("repair");

async function api<T>(path: string, body?: object): Promise<T> {
  const answer = await call(path, body);
  if (answer.error !== undefined) throw Object.assign(new Error(answer.error), { down: answer.down });
  return answer.data as T;
}

// ------------------------------------------------------------------ panel

const percent = (v: number) => `${Math.round(v * 100)} %`;
const decimal = (v: number) => v.toFixed(2);
const reach = (v: number) => (v ? `± ${v} LEDs` : "Off");

/** `hdr`: only shown for that kind of content. Without a capture, it is SDR. */
const SLIDERS = [
  { key: "brightness", label: "Brightness", max: 1, min: 0, step: 0.01, format: percent },
  {
    key: "saturation",
    label: "Saturation",
    max: 3,
    min: 0,
    step: 0.05,
    format: decimal,
    hint: "0 is grayscale, 1 is unchanged",
    hdr: false,
  },
  {
    key: "gamma",
    label: "Gamma",
    max: 2.5,
    min: 0.5,
    step: 0.05,
    format: decimal,
    hint: "Higher darkens the midtones",
    hdr: false,
  },
  {
    key: "saturation_hdr",
    label: "Saturation (HDR)",
    max: 3,
    min: 0,
    step: 0.05,
    format: decimal,
    hint: "0 is grayscale, 1 is unchanged",
    hdr: true,
  },
  {
    key: "gamma_hdr",
    label: "Gamma (HDR)",
    max: 2.5,
    min: 0.5,
    step: 0.05,
    format: decimal,
    hint: "Higher darkens the midtones",
    hdr: true,
  },
  {
    key: "smoothness",
    label: "Smoothness",
    max: 0.95,
    min: 0,
    step: 0.05,
    format: percent,
    hint: "Higher reacts more slowly",
  },
  {
    key: "diffusion",
    label: "Diffusion",
    max: 10,
    min: 0,
    step: 0.5,
    format: reach,
    hint: "Higher blends neighboring LEDs",
  },
] as const;

function describe(live: Live, state: State): string {
  const { paused, capture, fps, hdr, wled_error } = live.status;
  if (wled_error) return wled_error;
  if (!state.config.wled.host) return "No controller yet: open the configuration page";
  if (paused) return "Paused";
  return capture === "running" ? `Capturing ${hdr ? "HDR" : "SDR"}, ${fps} fps` : "Waiting for a game session";
}

function Content() {
  const [state, setState] = useState<State>();
  const [live, setLive] = useState<Live>();
  const [qr, setQr] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [down, setDown] = useState(false);
  const [repairing, setRepairing] = useState(false);
  const pending = useRef<{ timer?: ReturnType<typeof setTimeout>; light: Partial<Light> }>({ light: {} });

  const report = (e: unknown) => {
    setError((e as Error).message);
    setDown(Boolean((e as { down?: boolean }).down));
  };

  useEffect(() => {
    let closed = false;
    let revision = -1;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        const next = await api<Live>("live");
        if (closed) return;
        setLive(next);
        // Reading the settings while a slider moves would pull it back.
        if (next.revision !== revision && pending.current.timer === undefined) {
          revision = next.revision;
          setState(await api<State>("state"));
          setQr(await getQr());
        }
        setError(null);
        setDown(false);
      } catch (e) {
        if (!closed) report(e);
      }
      if (!closed) timer = setTimeout(poll, 1000);
    };
    poll();
    return () => {
      closed = true;
      clearTimeout(timer);
    };
  }, []);

  const setLight = (key: keyof Light, value: number) => {
    setState((s) => s && { ...s, config: { ...s.config, light: { ...s.config.light, [key]: value } } });
    pending.current.light[key] = value;
    pending.current.timer ??= setTimeout(() => {
      const { light } = pending.current;
      pending.current = { light: {} };
      api("config", { light }).catch(report);
    }, 100);
  };

  if (down || !state || !live) {
    if (!error) return null;
    return (
      <PanelSection title="Status">
        <PanelSectionRow>
          <Field label="Service" description={error} />
        </PanelSectionRow>
        <PanelSectionRow>
          <ButtonItem
            layout="below"
            disabled={repairing}
            onClick={async () => {
              setRepairing(true);
              const problem = await repair();
              if (problem) setError(problem);
              setRepairing(false);
            }}
          >
            {repairing ? "Repairing…" : "Repair"}
          </ButtonItem>
        </PanelSectionRow>
      </PanelSection>
    );
  }

  return (
    <>
      <PanelSection title="Status">
        <PanelSectionRow>
          <Field label="Service" description={error ?? describe(live, state)} />
        </PanelSectionRow>
        {state.config_error && (
          <PanelSectionRow>
            <Field label="The config file is not valid" description={state.config_error} />
          </PanelSectionRow>
        )}
        <PanelSectionRow>
          <ToggleField
            label="Capture"
            checked={!live.status.paused}
            onChange={(on) => {
              setLive({ ...live, status: { ...live.status, paused: !on } });
              api("capture", { paused: !on }).catch(report);
            }}
          />
        </PanelSectionRow>
        <PanelSectionRow>
          <ToggleField
            label="Capture at startup"
            checked={!state.config.capture.start_paused}
            onChange={(on) => {
              setState({ ...state, config: { ...state.config, capture: { start_paused: !on } } });
              api("config", { capture: { start_paused: !on } }).catch(report);
            }}
          />
        </PanelSectionRow>
      </PanelSection>

      <PanelSection title="Light">
        {SLIDERS.filter((s) => !("hdr" in s) || s.hdr === live.status.hdr).map(({ key, label, format, ...slider }) => (
          <PanelSectionRow key={key}>
            <SliderField
              label={`${label}: ${format(state.config.light[key])}`}
              description={"hint" in slider ? slider.hint : undefined}
              min={slider.min}
              max={slider.max}
              step={slider.step}
              value={state.config.light[key]}
              onChange={(value) => setLight(key, Math.round(value * 100) / 100)}
            />
          </PanelSectionRow>
        ))}
      </PanelSection>

      <PanelSection title="Configuration">
        <PanelSectionRow>
          <Field label="Open on a phone or a computer" description={state.url} />
        </PanelSectionRow>
        {qr && (
          <PanelSectionRow>
            <div style={{ display: "flex", justifyContent: "center", padding: "8px 0" }}>
              <img
                src={`data:image/svg+xml,${encodeURIComponent(qr)}`}
                alt={state.url}
                style={{ width: 180, background: "#fff" }}
              />
            </div>
          </PanelSectionRow>
        )}
      </PanelSection>
    </>
  );
}

// ------------------------------------------------------------------ full screen

const ROUTE = "/gamescope-led-sync/screen";
let screen: Screen = null;
let open = false;

function background(shown: Screen): string {
  if (!shown) return "#000";
  if ("color" in shown) return `rgb(${shown.color.join(",")})`;
  return `center / cover url(http://127.0.0.1:${shown.port}${shown.image})`;
}

/** Nothing but the calibration color or the game screenshot: the strip is
 * compared with it, and the daemon reads it through the capture. */
function FullScreen() {
  const [shown, setShown] = useState<Screen>(screen);

  useEffect(() => {
    open = true;
    const listener = addEventListener<[Screen]>("screen", (next) => next && setShown(next));
    return () => {
      open = false;
      removeEventListener("screen", listener);
      // Closed here and not from the page: what it was showing ends with it.
      if (screen) api("color" in screen ? "calibration/cancel" : "trial/close", {}).catch(() => {});
    };
  }, []);

  return (
    <Focusable
      autoFocus
      noFocusRing
      onActivate={() => {}}
      onCancelButton={() => Navigation.NavigateBack()}
      style={{ position: "fixed", inset: 0, zIndex: 10000, background: background(shown) }}
    >
      {null}
    </Focusable>
  );
}

function onScreen(next: Screen) {
  screen = next;
  if (next && !open) {
    open = true;
    Navigation.CloseSideMenus();
    Navigation.Navigate(ROUTE);
  } else if (!next && open) {
    Navigation.NavigateBack();
  }
}

export default definePlugin(() => {
  routerHook.addRoute(ROUTE, FullScreen, { exact: true });
  const listener = addEventListener<[Screen]>("screen", onScreen);
  // The interface may have been reloaded in the middle of a calibration.
  api<{ screen: Screen }>("screen")
    .then((answer) => onScreen(answer.screen))
    .catch(() => {});
  return {
    name: "Gamescope LED Sync",
    titleView: <div className={staticClasses.Title}>Gamescope LED Sync</div>,
    content: <Content />,
    icon: <FaLightbulb />,
    onDismount() {
      removeEventListener("screen", listener);
      routerHook.removeRoute(ROUTE);
    },
  };
});
