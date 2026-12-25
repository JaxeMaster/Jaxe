import catalog from "../../../schema/addons.json" with { type: "json" };
import type { Refusal } from "../../bridge/types.ts";
import type { Text } from "../../state/i18n.ts";
import type { PreviewArea, Stage, World } from "../preview.ts";
import type { KnownMod } from "./facts.ts";

const text = (key: string, ...args: Text["args"]): Text => ({ key, args });

const versions: Record<string, string> = { AddProne: "v1.0.1", AddSpotify: "v1.2.0" };

let order = [
  { name: "vehicle-names.dll", on: true, needs: "" },
  { name: "prone-firing.asi", on: true, needs: "" },
  { name: "night-traffic.asi", on: false, needs: "vehicle-names.dll" },
];

const isOn = (world: World, key: string) => world.values[key] === "On";

/** catalog::stays_out in src-tauri/src/addons, without what this PC has. */
function out(world: World, key: string): Text | null {
  const mod = catalog.mods.find((one) => one.key === key)!;
  if (!isOn(world, key) || !versions[key]) return null;
  if (isOn(world, "Multiplayer")) return text("addons.out.multiplayer");
  if (mod.vise === "Needed") return isOn(world, "ModMenu") ? null : text("addons.out.vise");
  return isOn(world, "Mods") ? null : text("addons.out.mods");
}

const mod = (world: World, key: string): KnownMod => ({ key, version: versions[key] ?? "", there: key in versions, out: out(world, key) });

let files = [
  "C:\\Games\\jaxe\\mods\\night-traffic.asi",
  "C:\\Games\\jaxe\\mods\\vehicle-names.dll",
  "C:\\Games\\jaxe\\bin\\mods\\a-mod-with-a-name-that-is-much-longer-than-the-names-of-most-other-mods.dll",
  "C:\\Users\\Player\\AppData\\Local\\jaxe\\mods\\prone-firing.asi",
];

/** Asks as the backend does: Enter takes the No. */
async function sure(stage: Stage, ...lines: Text[]): Promise<void> {
  if ((await stage.ask({ kind: "warning", lines, buttons: [text("ui.btn.No"), text("ui.btn.Yes")] })) !== 1) stage.cancel();
}

async function download(stage: Stage, step: Text): Promise<void> {
  for (let part = 0; part <= 1; part += 0.1) {
    stage.step(step, part);
    await stage.pause(180);
  }
}

/** A tool that gets the newest of something and tells so. */
const update = (name: string, end: Text) => (_: never, world: World) =>
  world.job(`addons.${name}`, async (stage) => {
    stage.step(text("addons.looking"));
    await stage.pause(700);
    await download(stage, text("app.download", "sample.zip"));
    return end;
  });

export const preview: PreviewArea = {
  refresh: (world) => world.fact("addons", { menuKey: "F5", mods: catalog.mods.map(({ key }) => mod(world, key)) }),
  actions: {
    mod: ({ key }: { key: string }, world) => mod(world, key),
    update: ({ key }: { key: string }, world) => {
      const known = catalog.mods.find((one) => one.key === key);
      if (!known) throw { kind: "unknown" } satisfies Refusal;
      return world.job("addons.update", async (stage) => {
        stage.step(text("addons.modLooking", known.name));
        await stage.pause(900);
        if (versions[key]) return text("addons.modNewest", known.name, versions[key]);
        await download(stage, text("app.download", `${known.name}.zip`));
        versions[key] = "v2.1.0";
        const why = out(world, key);
        const installed = text("addons.modInstalled", known.name, versions[key]);
        if (!isOn(world, key)) return text("addons.sentences", installed, text("addons.turnOn"));
        return why ? text("addons.sentences", installed, text("addons.outForNow", why)) : installed;
      });
    },
    delete: ({ key }: { key: string }, world) => {
      const known = catalog.mods.find((one) => one.key === key);
      if (!known) throw { kind: "unknown" } satisfies Refusal;
      return world.job("addons.delete", async (stage) => {
        await sure(stage, text("msg.deleteAddon", known.name), ...(known.loses ? [text("addons.losesForGood", known.loses)] : []));
        delete versions[key];
        world.change({ [key]: "Off" });
      });
    },
    files: () => files,
    deleteFile: ({ id }: { id: number }, world) => {
      const file = files[id];
      if (file === undefined) throw { kind: "unknown" } satisfies Refusal;
      return world.job("addons.deleteFile", async (stage) => {
        await sure(stage, text("msg.deleteMod"), text("addons.file", file));
        files = files.filter((one) => one !== file);
      });
    },
    order: () => order,
    saveOrder: (picks: { id: number; on: boolean; needs: string }[]) => {
      order = picks.map(({ id, on, needs }) => ({ name: order[id]!.name, on, needs: needs.trim() }));
    },
    openMods: () => {},
    openScripts: () => {},
    openAmd: () => false,
    updateVise: update("updateVise", text("addons.said", "VISE v0.9.10")),
    updateMultiplayer: update("updateMultiplayer", text("addons.sixmUpdated", "2026.12.24")),
    updateKerosene: update("updateKerosene", text("pkg.menuReady", catalog.kerosene.tag)),
    updateDirectx: update("updateDirectx", text("pkg.sdkReady", catalog.agility.version)),
    radio: (_: never, world) =>
      world.job("addons.radio", async (stage) => {
        await download(stage, text("app.download", "Custom Radio Station"));
        await stage.ask({ kind: "info", lines: [text("addons.radioDone"), text("addons.radioMusic")], buttons: [text("app.ok")] });
      }),
  },
};
