// Runs the backend's actions for the window, each with the settings the player sees.
import type { Bridge, Refusal } from "../bridge/index.ts";
import { t, type Text } from "../state/i18n.ts";
import type { Settings } from "../state/settings.ts";

/**
 * The actions that run although an edit could not be saved. An action is here when the code of its area in
 * src-tauri/src neither reads a setting to decide what it does nor changes one: it opens a folder or a page, looks
 * something up, or works on a file of its own. So is one that reads settings only to show something, as the backend
 * does by itself after every change, and the two that take a theme of the player's away again, which must always
 * work. Every other action stops, and so does every job: a new one too, until it is put here.
 */
export const WITHOUT_SETTINGS: ReadonlySet<string> = new Set([
  "addons.files",
  "addons.forgetMod",
  "addons.look",
  "addons.mod",
  "addons.openAmd",
  "addons.openFound",
  "addons.openMods",
  "addons.openScripts",
  "addons.order",
  "addons.saveOrder",
  "addons.switchMod",
  "controls.look",
  "fixes.heapCheck",
  "hardware.drives",
  "hardware.probe",
  "mcp.look",
  "neural.folder",
  "neural.look",
  "play.look",
  "play.renameSlot",
  "reports.open",
  "saves.profiles",
  "saves.sources",
  "shaders.inventory",
  "themes.back",
  "themes.check",
  "themes.folder",
  "themes.image",
  "themes.read",
  "themes.reset",
  "updates.notes",
  "updates.open",
  "updates.releases",
]);

/** The actions the window runs by itself. One that stops says nothing: the player did not ask for it. */
const BY_ITSELF: ReadonlySet<string> = new Set(["start.sync"]);

export interface Runner {
  bridge: Pick<Bridge, "run" | "preview">;
  settings: Pick<Settings, "saved" | "error" | "state">;
  toast(text: string, glyph?: string): void;
  /** Says in a dialog why an action failed. */
  fail(lines: readonly Text[]): void;
}

/** `run` of the app: undefined when the action was not done, which the player was told. */
export function runner({ bridge, settings, toast, fail }: Runner) {
  return async function run<T>(name: string, input: unknown = null): Promise<T | undefined> {
    // The backend works with what jaxe.ini has. Without the edits of the window in it, Play would start the game with
    // other settings than the window shows, and a saved setup would hold them.
    if (!(await settings.saved()) && !WITHOUT_SETTINGS.has(name)) {
      // The banner above the page says the same, with "Try again". A value that was not accepted has its own message.
      const { state, error } = settings;
      const why = state === "missing" || state === "unreadable" ? `app.${state}` : error === "busy" ? "app.saveBusy" : error === "failed" ? "app.saveFailed" : "";
      if (why && !BY_ITSELF.has(name)) toast(t(why), "E7BA");
      return;
    }
    try {
      return (await bridge.run(name, input)) as T;
    } catch (reason) {
      const { kind, lines } = { kind: "unknown", lines: [], ...(reason as Partial<Refusal>) };
      if (kind === "busy") toast(t("app.busy"), "E946");
      else if (kind === "unknown" && bridge.preview) toast(t("app.previewOnly"), "E946");
      else if (kind === "unknown") {
        console.error(name, reason);
        fail([]);
      } else if (lines.length) fail(lines);
      return;
    }
  };
}
