// The mods and add-ons. The Rust side is src-tauri/src/addons.
import type { App } from "../../app.ts";
import { showQuestion } from "../../shell/jobs.ts";
import { adjust } from "../../state/i18n.ts";
import type { Area, Tool } from "../area.ts";
import { addCard, followAdds } from "./add.ts";
import { followSwitches } from "./catalog.ts";
import { openDeleteMod } from "./delete.ts";
import { followDrags } from "./drag.ts";
import type {} from "./facts.ts";
import { under } from "./mods.ts";
import { findCard } from "./find.ts";
import { installedCard } from "./installed.ts";
import { openModOrder } from "./order.ts";
import { withMenuKey } from "./rules.ts";

async function openAmdSoftware(app: App): Promise<void> {
  if ((await app.run<boolean>("addons.openAmd")) !== false) return;
  await showQuestion({ kind: "info", lines: [{ key: "addons.noAmd", args: [] }], buttons: [{ key: "app.ok", args: [] }] });
}

const tools: Record<string, Tool> = {
  "Delete Mod": { run: openDeleteMod },
  "Mod Order": { run: openModOrder },
  "Open Mods Folder": { run: (app) => app.run("addons.openMods") },
  "Open VISE Scripts Folder": { run: (app) => app.run("addons.openScripts") },
  "Get Custom Radio": { run: (app) => app.job("addons.radio") },
  "Update Multiplayer": { run: (app) => app.job("addons.updateMultiplayer") },
  "Update VISE": { run: (app) => app.job("addons.updateVise") },
  "Update Kerosene": { run: (app) => app.job("addons.updateKerosene") },
  "Update DirectX": { run: (app) => app.job("addons.updateDirectx") },
  "AMD Fluid Motion Frames": { run: openAmdSoftware },
};

export const area: Area = {
  below: { "Mods/Mods and content": [installedCard, addCard], "Mods/Community mods": [findCard] },
  under,
  tools,
  start: (app, signal) => {
    for (const key of ["lbl.ModMenu", "help.ModMenu"]) adjust(key, (text) => withMenuKey(key, text, app.facts.known.addons?.menuKey));
    followSwitches(app, signal);
    followAdds(app, signal);
    followDrags(app, signal);
  },
};
