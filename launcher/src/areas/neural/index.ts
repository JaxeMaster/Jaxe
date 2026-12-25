// Neural rendering: AMD-NR, native Mochi, XeSS and ANR. The Rust side is src-tauri/src/neural.
import { adjust, t } from "../../state/i18n.ts";
import type { Area } from "../area.ts";
import { managedHint, packagesCard } from "./card.ts";
import { followPicks, install } from "./downloads.ts";
import type {} from "./facts.ts";
import { isNative } from "./rules.ts";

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
    // The presets do something else in the engine's own runtime.
    adjust("help.AmdNrQuickPreset", (text) => (isNative(app.settings.values) ? t("nr.nativePreset") : text));
    followPicks(app, signal);
  },
};
