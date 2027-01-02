// The launcher without a backend, for a plain browser and for macOS: sample settings that live as long as the page, and
// the areas' own stand-ins for what the backend does.
import { previews, type Stage, type World } from "../areas/preview.ts";
import { defaults, rows } from "../state/schema.ts";
import type { FileState, SaveError, Snapshot } from "../state/settings.ts";
import { savedSwitches } from "../state/values.ts";
import type { Bridge, Frame, JobNews, Refusal } from "./types.ts";

/** A few changed settings, so counts and dots have something to show. */
const sample = {
  Console: "Series X",
  Resolution: "1440p",
  Upscaler: "FSR",
  UpscaleQuality: "Quality",
  CameraFov: "1.1",
  Overlay: "On",
  FrameGen: "FSR 2x",
  D_texture_detail: "full",
};

class Cancelled extends Error {}

export function previewBridge(): Bridge {
  const values: Record<string, string> = { Ultrawide: "Off", CheckUpdatesOnPlay: "Off" };
  for (const key of rows.keys()) values[key] = defaults[key] ?? "";
  Object.assign(values, sample);
  let serial = 1;
  let state: FileState = "ready";
  let refuse: SaveError | undefined;
  let only: string | undefined;
  let tell: (snapshot: Snapshot) => void = () => {};
  let tellFact: (name: string, value: unknown) => void = () => {};
  let tellJob: (news: JobNews) => void = () => {};
  const snapshot = (): Snapshot => ({ serial, state, values: { ...values } });

  const facts: Record<string, unknown> = Object.assign({}, ...Object.values(previews).map((area) => area.facts));
  let jobs = 0;
  let live: { id: number; cancel(): void; answer(number: number, button: number | null): void } | undefined;

  function job(name: string, work: (stage: Stage) => Promise<Awaited<ReturnType<Parameters<World["job"]>[1]>>>): number {
    if (live) throw { kind: "busy" } satisfies Refusal;
    const id = ++jobs;
    let stop: (error: Cancelled) => void = () => {};
    const stopped = new Promise<never>((_, reject) => (stop = reject));
    stopped.catch(() => {});
    let questions = 0;
    let answered: (button: number | null) => void = () => {};
    live = { id, cancel: () => stop(new Cancelled()), answer: (number, button) => number === questions && answered(button) };
    tellJob({ type: "started", id, name });
    const stage: Stage = {
      step: (text, part) => tellJob({ type: "step", id, text, part: part ?? null }),
      ask: (question) => {
        const answer = new Promise<number | null>((resolve) => (answered = resolve));
        tellJob({ type: "question", id, number: ++questions, question });
        return Promise.race([answer, stopped]);
      },
      pause: (milliseconds) => Promise.race([new Promise<void>((resolve) => setTimeout(resolve, milliseconds)), stopped]),
      cancel: () => {
        throw new Cancelled();
      },
    };
    const end = (news: Pick<JobNews & { type: "ended" }, "outcome" | "lines" | "text">) => {
      live = undefined;
      tellJob({ type: "ended", id, name, ...news });
      refresh();
    };
    // Not before the caller has the number.
    setTimeout(() => {
      work(stage).then(
        (text) => end({ outcome: "done", lines: [], text: text ?? null }),
        (error: unknown) => {
          if (error instanceof Cancelled) return end({ outcome: "cancelled", lines: [], text: null });
          const { lines } = { lines: [], ...(error as Partial<Refusal>) };
          if (!lines.length) console.error(error);
          end({ outcome: "failed", lines, text: null });
        },
      );
    });
    return id;
  }

  const change = (changes: Record<string, string>, own: boolean) => (Object.assign(values, changes), serial++, tell({ ...snapshot(), own }), refresh());
  const world: World = {
    values,
    change: (changes) => change(changes, true),
    fact: (name, value) => ((facts[name] = value), tellFact(name, value)),
    job,
  };
  const refresh = () => Object.values(previews).forEach((area) => area.refresh?.(world));

  // For trying out, from the browser's console, what only another program or a full disk can cause.
  Object.assign(window, {
    jaxePreview: {
      outside: (changes: Record<string, string>) => change(changes, false),
      fact: world.fact,
      state: (next: FileState) => ((state = next), serial++, tell(snapshot())),
      // With a key, only saves that have it fail: `failSaves("refused", "Extra")` is the player who does not allow a switch.
      failSaves: (error?: SaveError, key?: string) => ((refuse = error), (only = key)),
      values: () => ({ ...values }),
    },
  });

  return {
    preview: true,
    boot: async () => {
      refresh();
      return { version: "2026.12.24.1", settings: snapshot(), facts: { ...facts } };
    },
    save: async (changes) => {
      if (refuse && (!only || only in changes)) throw refuse;
      // The backend cleans typed text, see `accept_switches` in schema.rs.
      Object.assign(values, changes, "Extra" in changes ? { Extra: savedSwitches(changes.Extra!) } : {});
      serial++;
      refresh();
      return snapshot();
    },
    open: async (item) => {
      if (item === "bindings") throw "missing";
      throw "failed";
    },
    run: async (name, input) => {
      const at = name.indexOf(".");
      const action = previews[name.slice(0, at)]?.actions?.[name.slice(at + 1)];
      if (!action) throw { kind: "unknown" } satisfies Refusal;
      return (await action(input as never, world)) ?? null;
    },
    answer: (id, number, button) => live?.id === id && live.answer(number, button),
    cancel: () => live?.cancel(),
    onSettings: async (listener) => void (tell = listener),
    onFact: async (listener) => void (tellFact = listener),
    onJob: async (listener) => void (tellJob = listener),
  };
}

export function browserFrame(): Frame {
  return {
    native: false,
    minimize: () => {},
    toggleMaximize: () => {},
    close: () => {},
    onMaximized: () => {},
    onClose: () => {},
    width: async () => window.innerWidth,
    zoom: (factor) => (document.documentElement.style.zoom = String(factor)),
  };
}
