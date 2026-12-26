import catalog from "../../../schema/addons.json" with { type: "json" };
import type { Refusal } from "../../bridge/types.ts";
import type { Text } from "../../state/i18n.ts";
import type { PreviewArea, Stage, World } from "../preview.ts";
import type { AddPlan, InstalledMod, KnownMod } from "./facts.ts";

const text = (key: string, ...args: Text["args"]): Text => ({ key, args });

const versions: Record<string, string> = { AddProne: "v1.0.1" };

let order = [
  { name: "vehicle-names.dll", on: true, needs: "" },
  { name: "prone-firing.asi", on: true, needs: "" },
  { name: "night-traffic.asi", on: false, needs: "vehicle-names.dll" },
];

const isOn = (world: World, key: string) => world.values[key] === "On";

/** catalog::stays_out in src-tauri/src/addons, without what this PC has. */
function out(world: World, key: string): Text | null {
  const mod = catalog.mods.find((one) => one.key === key);
  if (!mod) throw { kind: "unknown" } satisfies Refusal;
  if (!isOn(world, key) || !versions[key]) return null;
  if (isOn(world, "Multiplayer")) return text("addons.out.multiplayer");
  if (key === "AddPandaMart" || key === "AddHustling") {
    return isOn(world, "ModMenu") ? null : text("addons.out.minimum", key === "AddPandaMart" ? "0.9.8" : "0.5.0");
  }
  if (mod.vise === "Needed") return isOn(world, "ModMenu") ? null : text("addons.out.vise");
  return isOn(world, "Mods") ? null : text("addons.out.mods");
}

const mod = (world: World, key: string): KnownMod => ({ key, version: versions[key] ?? "", there: key in versions, out: out(world, key) });

let files = [
  "C:\\Games\\jaxe\\mods\\night-traffic.asi",
  "C:\\Games\\jaxe\\mods\\vehicle-names.dll",
  "C:\\Games\\jaxe\\bin\\mods\\a-mod-with-a-name-that-is-much-longer-than-the-names-of-most-other-mods.dll",
  "C:\\Users\\Player\\AppData\\Local\\jaxe\\mods\\prone-firing.asi",
  "C:\\Users\\Player\\AppData\\Local\\jaxe\\mods\\vehicle-names.dll",
  "C:\\Games\\jaxe\\mods\\quicksave.dll",
];

const numbers: string[] = [];
const numberOf = (path: string): number => (numbers.includes(path) ? numbers.indexOf(path) : numbers.push(path) - 1);

/** manage::list in src-tauri/src/addons, for the sample files. */
function installed(): InstalledMod[] {
  return files.map((path) => {
    const name = path.split("\\").at(-1)!;
    const rule = order.find((one) => one.name === name);
    const [jaxes, hidden] = [name === "quicksave.dll", files.find((one) => one.endsWith(`\\${name}`)) !== path];
    const on = rule?.on ?? true;
    const out = rule?.needs && !order.find((one) => one.name === rule.needs)?.on ? rule.needs : undefined;
    return {
      id: numberOf(path),
      name,
      folder: path.includes("AppData") ? "shared" : path.includes("\\bin\\") ? "bin" : "mods",
      size: 40_000 + name.length * 91_000,
      version: name.startsWith("night") ? "2.0.1.0" : "",
      product: name.startsWith("night") ? "Night Traffic" : "",
      on: jaxes || hidden ? null : on,
      why: jaxes ? text("addons.own.jaxe") : hidden ? text("addons.own.hidden") : on && out ? text("addons.own.needs", out) : null,
      loads: !hidden && on && !out,
      own: !jaxes,
    };
  });
}

/** A look at a zip that has all a mod can come with. */
const sample: Omit<AddPlan, "id"> = {
  source: "night-traffic-2.1.zip",
  size: 1_482_240,
  sha256: "5B1C0E7D2F6A49C3B8E1D4A7F0C3962E8B5D1A4C7F0E3B6D9A2C5F8E1B4D7A0C",
  mods: [{ name: "night-traffic.asi", size: 2_316_800, version: "2.1.0.0", product: "Night Traffic", sha256: "C4A1F7E09B3D5C286E1A4F7B0D3C69258E1B4D7A0C3F6E9B2D5A8C1F4E7B0D3A" }],
  with: ["night-traffic\\", "night-traffic.ini"],
  files: 14,
  bytes: 3_960_000,
  replaces: ["mods\\night-traffic.asi", "mods\\night-traffic.ini"],
  shared: [],
  shadows: [],
  off: ["night-traffic.asi"],
};
let adding: AddPlan | null = null;
let looks = 0;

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
  refresh: (world) => world.fact("addons", { menuKey: "F5", mods: catalog.mods.map(({ key }) => mod(world, key)), adding, installed: { mods: installed(), broken: null, stops: false }, found: ["fp-drivecam"] }),
  actions: {
    look: () => null,
    mod: ({ key }: { key: string }, world) => mod(world, key),
    update: ({ key }: { key: string }, world) => {
      const known = catalog.mods.find((one) => one.key === key);
      if (!known) throw { kind: "unknown" } satisfies Refusal;
      return world.job("addons.update", async (stage) => {
        stage.step(text("addons.modLooking", known.name));
        await stage.pause(900);
        if (versions[key]) return text("addons.modNewest", known.name, versions[key]);
        await download(stage, text("app.download", `${known.name}.zip`));
        versions[key] = key === "AddPandaMart" ? "v8" : "v2.1.0";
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
    switchMod: ({ id, on }: { id: number; on: boolean }, world) => {
      const name = numbers[id]?.split("\\").at(-1);
      if (name === undefined) throw { kind: "unknown" } satisfies Refusal;
      const rule = order.find((one) => one.name === name);
      if (rule) rule.on = on;
      else order = [...order, { name, on, needs: "" }];
      preview.refresh!(world);
    },
    deleteMod: ({ id }: { id: number }, world) => {
      const file = numbers[id];
      if (file === undefined) throw { kind: "unknown" } satisfies Refusal;
      return world.job("addons.deleteMod", async (stage) => {
        await sure(stage, text("msg.deleteMod"), text("addons.file", file));
        files = files.filter((one) => one !== file);
      });
    },
    openFound: () => {},
    order: () => order,
    saveOrder: (picks: { id: number; on: boolean; needs: string }[], world) => {
      order = picks.map(({ id, on, needs }) => ({ name: order[id]!.name, on, needs: needs.trim() }));
      preview.refresh!(world);
    },
    pickMod: (_: never, world) =>
      world.job("addons.pickMod", async (stage) => {
        stage.step(text("addons.add.reading", sample.source));
        await stage.pause(500);
        adding = { ...sample, id: ++looks };
      }),
    addMod: ({ id, sure }: { id: number; sure?: boolean }, world) => {
      const plan = adding;
      if (!plan || plan.id !== id || sure !== true) throw { kind: "unknown" } satisfies Refusal;
      return world.job("addons.addMod", async (stage) => {
        stage.step(text("addons.add.placing"));
        await stage.pause(400);
        const names = plan.mods.map(({ name }) => name);
        files = [...files, ...names.map((name) => `C:\\Games\\jaxe\\mods\\${name}`).filter((file) => !files.includes(file))];
        order = [...order, ...names.filter((name) => !order.some((rule) => rule.name === name)).map((name) => ({ name, on: true, needs: "" }))];
        adding = null;
        return text(isOn(world, "Mods") ? "addons.add.done" : "addons.add.doneOff", names.join(", "));
      });
    },
    forgetMod: ({ id }: { id: number }, world) => {
      if (adding?.id === id) adding = null;
      preview.refresh!(world);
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
