import type { Bridge, Frame } from "./types.ts";

export type { Boot, Bridge, Frame, Item, JobNews, Question, Refusal } from "./types.ts";

/** The real backend inside the app; sample data in a browser and in the macOS app, which has none. */
export async function connect(): Promise<{ bridge: Bridge; frame: Frame }> {
  const app = "__TAURI_INTERNALS__" in window;
  if (app && !("__JAXE_PREVIEW__" in window)) {
    const { tauriBridge, tauriFrame } = await import("./tauri.ts");
    return { bridge: tauriBridge, frame: tauriFrame() };
  }
  const { previewBridge, browserFrame } = await import("./preview.ts");
  const frame = app ? (await import("./tauri.ts")).tauriFrame() : browserFrame();
  return { bridge: previewBridge(), frame };
}
