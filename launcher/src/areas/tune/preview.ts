import type { Text } from "../../state/i18n.ts";
import type { PreviewArea } from "../preview.ts";
import type { TuneResult } from "./facts.ts";
import { frames, report, samples } from "./samples.ts";

const text = (key: string, ...args: (string | Text)[]): Text => ({ key, args });
const ok = [text("app.ok")];

/** A PC that reaches 60 fps with the second of the reductions, and no other frame rate above it. */
const runs = [
  { name: text("tune.step.profile"), fps: "48.2", sets: {} },
  { name: text("tune.step.less"), fps: "57.35", sets: { D_lod_scale: "0.75", D_grass_lod: "0.5" } },
  { name: text("tune.step.lesser"), fps: "61.4", sets: { D_lod_scale: "0.75", D_grass_lod: "0.25", D_small_cull_threshold: "2" } },
];

function sample(id: string) {
  const found = samples.find((run) => run.id === id);
  if (!found) throw { kind: "unknown" };
  return found;
}

let last: TuneResult | undefined;
/** Each benchmark of the preview ends as the next of the samples. */
let benchmarks = 0;

export const preview: PreviewArea = {
  actions: {
    tune: ({ target }: { target: number }, world) =>
      world.job("tune.tune", async (stage) => {
        const lines = [text("tune.ask.what"), text("tune.ask.how", String(target)), text("tune.ask.start")];
        if ((await stage.ask({ kind: "warning", lines, buttons: [text("ui.btn.Yes"), text("ui.btn.No")] })) !== 0) return;
        const results: Text[] = [];
        let best = { name: text(""), fps: "0", sets: {} };
        for (const [i, { name: plain, fps, sets }] of runs.entries()) {
          const name = text("tune.step.scale", plain, "Quality");
          stage.step(text("tune.progress", String(i + 1), String(runs.length), text("tune.phase.measuring"), name));
          await stage.pause(1200);
          results.push(text("tune.reading", name, fps, `run-20261224-12000${i}.log.err`));
          best = { name, fps, sets };
          if (Number(fps) >= target) break;
        }
        const detail = Object.keys(world.values).filter((key) => key.startsWith("D_"));
        const to: Record<string, string> = {
          ...Object.fromEntries(detail.map((key) => [key, "Profile"])),
          Resolution: "1080p",
          Upscaler: "FSR",
          Taa: "Default",
          UpscaleQuality: "Quality",
          ...best.sets,
          FrameRate: String(target),
        };
        const changes = Object.entries(to)
          .map(([key, value]) => ({ key, from: world.values[key] ?? "", to: value }))
          .filter((change) => change.from !== change.to);
        world.change(to);
        const { name, fps } = best;
        const head = Number(fps) >= target ? text("tune.kept", name, fps, String(target)) : text("tune.closest", String(target), name, fps);
        // One that changed nothing leaves the Undo of the one before.
        last = { head, results, changes: changes.length > 0 ? changes : (last?.changes ?? []) };
        world.fact("tune", last);
        stage.step(head, 1);
        await stage.ask({ kind: "info", lines: [head, ...results, text("tune.line", "logs\\tune-20261224-120400.txt")], buttons: ok });
      }),
    undo: (_: null, world) => {
      if (!last) return;
      const back = last.changes.filter(({ key, to }) => world.values[key] === to);
      world.change(Object.fromEntries(back.map(({ key, from }) => [key, from])));
      last = undefined;
      world.fact("tune", null);
    },
    benchmark: (_: { accepted: boolean }, world) =>
      world.job("tune.benchmark", async (stage) => {
        stage.step(text("tune.bench.runs"));
        await stage.pause(3000);
        // A new one each time, as each run has a folder of its own.
        const { id, state } = samples[benchmarks++ % samples.length]!;
        // A clean lap is the first of the two that decide about CPU balancing.
        world.fact("benchmark", { id, notes: state === "comparable" ? [text("tune.bench.trialFirst")] : [] });
      }),
    report: ({ id }: { id: string }) => report(sample(id)),
    history: () => ({ runs: samples, total: samples.length }),
    frames: ({ id }: { id: string }) => frames(sample(id)),
  },
};
