import { schema } from "../../state/schema.ts";
import type { PreviewArea, World } from "../preview.ts";
import type { Flicker, FlickerAct, FlickerMode, FixRow } from "./facts.ts";

// A Radeon RX 9000 card with Series X settings.
const test = "v1-preview-moving";
let trial = false;

type Switches = [name: string, value: string][];

const switchesOf = ({ values }: World): Switches =>
  (values.Extra ?? "")
    .split(";")
    .filter((entry) => entry.trim())
    .map((entry) => entry.trim().split("=", 2) as [string, string]);

const save = (world: World, switches: Switches) => world.change({ Extra: switches.map((entry) => entry.join("=")).join(";") });

const fixOf = (key: string) => schema.fixes.find((fix) => fix.key === key)!;

function rowOf(key: string, world: World): FixRow {
  const { switches, settings } = fixOf(key);
  const extra = new Map(switchesOf(world));
  const on = switches.every(([name, value]) => extra.get(name) === value) && settings.every(([name, value]) => world.values[name] === value);
  const row: FixRow = { key, state: on ? "on" : "off", on, act: on ? null : "apply", reset: on, hidden: false, ignored: [] };
  if (key === "nvidiaMesh") return { ...row, state: "unavailable", act: null, hidden: true };
  if (key === "reticle9000" && !on) return { ...row, state: "auto", on: true, act: null };
  if (key === "radeonLighting" && extra.has("JAXE_ALIAS_SHARE")) return { ...row, ignored: ["JAXE_ALIAS_SHARE"] };
  return row;
}

function flicker({ values }: World): Flicker {
  const mode = (values.FlickerProtection ?? "Auto") as FlickerMode;
  const card = { mode, generation: "RDNA4", console: "Series X", key: test, action: "moving", acts: [], news: false };
  if (mode === "Off") return { ...card, state: "disabled", action: null };
  if (values.FlickerSaved === test) return { ...card, state: "saved", acts: ["undo"] };
  if (trial) return { ...card, state: "trial", acts: ["cancel"] };
  if (mode === "Aggressive") return { ...card, state: "forcing" };
  return { ...card, state: "detected", acts: ["try"], news: true };
}

function refresh(world: World): void {
  const rows = schema.fixes.map(({ key }) => rowOf(key, world));
  world.fact("fixes", { rows, applied: rows.filter((row) => row.reset).length });
  world.fact("flicker", flicker(world));
}

export const preview: PreviewArea = {
  refresh,
  actions: {
    apply: ({ key }: { key: string }, world) => {
      const { switches, settings } = fixOf(key);
      const names = new Set(switches.map(([name]) => name));
      if (switches.length) save(world, [...switchesOf(world).filter(([name]) => !names.has(name)), ...switches]);
      else world.change(Object.fromEntries(settings.map(([name, on]) => [name, on])));
      return { key: "ui.fixApplied", args: [] };
    },
    reset: ({ key }: { key: string }, world) => {
      const { switches, settings } = fixOf(key);
      const names = new Set(switches.map(([name]) => name));
      if (switches.length) save(world, switchesOf(world).filter(([name]) => !names.has(name)));
      else world.change(Object.fromEntries(settings.map(([name, , off]) => [name, off])));
      return { key: "ui.fixReset", args: [] };
    },
    flicker: ({ choice }: { choice: FlickerMode | FlickerAct }, world) => {
      trial = choice === "try";
      if (choice === "Auto" || choice === "Off" || choice === "Aggressive") world.change({ FlickerProtection: choice });
      else if (choice === "keep") world.change({ FlickerSaved: test });
      else if (choice === "undo") world.change({ FlickerSaved: "", FlickerProtection: "Auto" });
      else refresh(world);
    },
  },
};
