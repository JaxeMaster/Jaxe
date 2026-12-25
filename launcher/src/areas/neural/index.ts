// Neural rendering: AMD-NR, XeSS and ANR. The Rust side is src-tauri/src/neural.
import type { Area } from "../area.ts";
import { managedHint, packagesCard } from "./card.ts";
import { followPicks, install } from "./downloads.ts";
import type {} from "./facts.ts";

export const area: Area = {
  below: { "Neural/Quick setup": [managedHint, packagesCard] },
  tools: {
    "Get XeSS": { run: (app) => app.job("neural.xess") },
    "Get AMD-NR Suite": { run: (app) => install(app, "suite") },
    "Get AMD-NR Mochi": { run: (app) => install(app, "mochi") },
    "Get AMD-NR Launcher": { run: (app) => install(app, "launcher") },
    "Open AMD-NR Folder": { run: (app) => app.run("neural.folder") },
    "Get ANR FG": { run: (app) => app.job("neural.anr") },
  },
  start(app, signal) {
    followPicks(app, signal);
  },
};
