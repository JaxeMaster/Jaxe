// The launcher without a backend, for a plain browser and for macOS: sample settings that live as long as the page.
import { defaults, rows } from "../state/schema.ts";
import type { FileState, SaveError, Snapshot } from "../state/settings.ts";
import type { Bridge, Frame } from "./types.ts";

/** A few changed settings, so counts and dots have something to show. */
const sample = {
  Console: "Series X",
  Resolution: "1440p",
  Upscaler: "FSR",
  UpscaleQuality: "Quality",
  CameraFov: "1.1",
  Overlay: "On",
  FrameGen: "FSR 2x",
  D_texture_detail: "full",
};

export function previewBridge(): Bridge {
  const values: Record<string, string> = { Ultrawide: "Off", CheckUpdatesOnPlay: "Off" };
  for (const key of rows.keys()) values[key] = defaults[key] ?? "";
  Object.assign(values, sample);
  let serial = 1;
  let state: FileState = "ready";
  let refuse: SaveError | undefined;
  let tell: (snapshot: Snapshot) => void = () => {};
  const snapshot = (): Snapshot => ({ serial, state, values: { ...values } });

  // For trying out, from the browser's console, what only another program or a full disk can cause.
  Object.assign(window, {
    jaxePreview: {
      outside: (changes: Record<string, string>) => (Object.assign(values, changes), serial++, tell(snapshot())),
      state: (next: FileState) => ((state = next), serial++, tell(snapshot())),
      failSaves: (error?: SaveError) => (refuse = error),
      values: () => ({ ...values }),
    },
  });

  return {
    preview: true,
    boot: async () => ({ version: "preview", rx6000: false, settings: snapshot() }),
    save: async (changes) => {
      if (refuse) throw refuse;
      Object.assign(values, changes);
      serial++;
      return snapshot();
    },
    open: async (item) => {
      if (item === "bindings") throw "missing";
      throw "failed";
    },
    onSettings: async (listener) => void (tell = listener),
  };
}

export function browserFrame(): Frame {
  return {
    native: false,
    minimize: () => {},
    toggleMaximize: () => {},
    close: () => {},
    onMaximized: () => {},
    onClose: () => {},
    width: async () => window.innerWidth,
    zoom: (factor) => (document.documentElement.style.zoom = String(factor)),
  };
}
