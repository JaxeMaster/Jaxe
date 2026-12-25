// The player's own themes. The Rust side is src-tauri/src/themes.
import type { Area } from "../area.ts";
import { startEditor } from "./editor.ts";
import { ownThemes } from "./row.ts";
import { startTrials } from "./trial.ts";

export const area: Area = {
  under: { Theme: ownThemes },
  start: (app, signal) => {
    startEditor(app, signal);
    startTrials(app, signal);
  },
};
