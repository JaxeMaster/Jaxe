import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { Bridge, Frame } from "./types.ts";

const on = async <T>(event: string, listener: (payload: T) => void) => void (await listen<T>(event, ({ payload }) => listener(payload)));

export const tauriBridge: Bridge = {
  preview: false,
  boot: () => invoke("boot"),
  save: (changes) => invoke("save_settings", { changes }),
  open: (item) => invoke("open_item", { item }),
  run: (name, input) => invoke("run", { name, input }),
  answer: (job, number, button) => void invoke("answer", { job, number, button }),
  cancel: () => void invoke("cancel"),
  onSettings: (listener) => on("settings-changed", listener),
  onFact: (listener) => on<{ name: string; value: unknown }>("fact", ({ name, value }) => listener(name, value)),
  onJob: (listener) => on("job", listener),
};

export function tauriFrame(): Frame {
  const window = getCurrentWindow();
  return {
    native: true,
    minimize: () => void window.minimize(),
    toggleMaximize: () => void window.toggleMaximize(),
    close: () => void window.close(),
    onMaximized: (listener, signal) => {
      const tell = async () => listener(await window.isMaximized());
      void window.onResized(() => void tell()).then((stop) => (signal.aborted ? stop() : signal.addEventListener("abort", stop)));
      void tell();
    },
    onClose: (mayClose) =>
      void window.onCloseRequested(async (event) => {
        if (!(await mayClose())) event.preventDefault();
      }),
    width: async () => (await window.innerSize()).width / (await window.scaleFactor()),
    zoom: (factor) => void getCurrentWebview().setZoom(factor),
  };
}
