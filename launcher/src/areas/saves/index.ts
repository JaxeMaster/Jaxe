// The tools for save games. Which folders and files there are is known to the backend only; it numbers what it lists.
import type { Area } from "../area.ts";
import { openProfiles } from "./profiles.ts";
import { openSources } from "./sources.ts";

export const area: Area = {
  tools: {
    "Save Profiles": { run: openProfiles },
    "Import Saves from Other Launchers": { run: (app) => openSources(app, false) },
    "Restore Save Backup": { run: (app) => openSources(app, true) },
    "Import Save Folder": { run: (app) => app.job("saves.folder") },
    "Import Save": { run: (app) => app.job("saves.file") },
    "Load Save Preset": { run: (app) => app.job("saves.preset") },
    "Reset Game Settings": { run: (app) => app.job("saves.resetGame") },
  },
};
