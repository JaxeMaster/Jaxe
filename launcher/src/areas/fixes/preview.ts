import { schema } from "../../state/schema.ts";
import type { PreviewArea, World } from "../preview.ts";
import type { Flicker, FlickerAct, FlickerMode, FixRow, HeapAct, ShaderHeap } from "./facts.ts";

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

const text = (key: string, ...args: string[]) => ({ key, args });
const profile = "Jaxe (shader heap)";

/** NVIDIA's shader heap in each state the backend knows. The sample PC has a Radeon card, so none shows by itself:
 * `jaxePreview.fact("shaderHeap", { state: "notSet", mb: null, foreign: false, acts: ["set"], wantMb: 2048 })` in the
 * browser's console does. */
export const heaps = {
  notSet: { state: "notSet", mb: null, foreign: false, acts: ["set"], wantMb: 2048 },
  set: { state: "set", mb: 2048, foreign: false, acts: ["remove"], wantMb: 2048 },
  low: { state: "set", mb: 512, foreign: false, acts: ["set", "remove"], wantMb: 2048 },
  foreign: { state: "set", mb: 1024, foreign: true, acts: [], wantMb: 2048 },
  unknown: { state: "unknown", mb: null, foreign: false, acts: [], wantMb: 2048 },
} satisfies Record<string, ShaderHeap>;

const heapQuestions = {
  set: [text("fixes.heapAskSet", "2048"), text("fixes.heapSetWhat", profile), text("fixes.heapAdmin"), text("fixes.heapUndo"), text("fixes.heapEffect")],
  remove: [text("fixes.heapAskRemove"), text("fixes.heapRemoveWhat", profile), text("fixes.heapAdmin"), text("fixes.heapRedo")],
};

export const preview: PreviewArea = {
  refresh,
  actions: {
    heap: ({ act }: { act: HeapAct }, world) =>
      world.job("fixes.heap", async (stage) => {
        stage.step(text("fixes.heapReading"));
        const button = act === "set" ? text("fixes.heapSetButton", "2048") : text("fixes.heapRemoveButton");
        if ((await stage.ask({ kind: "question", lines: heapQuestions[act], buttons: [button, text("ui.btn.Cancel")] })) !== 0) stage.cancel();
        stage.step(text("fixes.heapAsk"));
        await stage.pause(1200);
        stage.step(text("fixes.heapStep"));
        await stage.pause(600);
        world.fact("shaderHeap", act === "set" ? heaps.set : heaps.notSet);
        return act === "set" ? text("fixes.heapDone", "2048") : text("fixes.heapRemoved");
      }),
    heapCheck: (_, world) => void setTimeout(() => world.fact("shaderHeap", heaps.notSet), 600),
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
