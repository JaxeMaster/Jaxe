import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { Bridge, Frame } from "./types.ts";

export const tauriBridge: Bridge = {
  preview: false,
  boot: () => invoke("boot"),
  save: (changes) => invoke("save_settings", { changes }),
  open: (item) => invoke("open_item", { item }),
  onSettings: async (listener) => void (await listen("settings-changed", (event) => listener(event.payload as Parameters<typeof listener>[0]))),
};

export function tauriFrame(): Frame {
  const window = getCurrentWindow();
  return {
    native: true,
    minimize: () => void window.minimize(),
    toggleMaximize: () => void window.toggleMaximize(),
    close: () => void window.close(),
    onMaximized: (listener) => {
      const tell = async () => listener(await window.isMaximized());
      void window.onResized(() => void tell());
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
