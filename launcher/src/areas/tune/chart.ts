// Where the frames of a run go in its chart, and which runs may stand beside each other. No DOM here, so Node tests it
// as it is. `plot`, `ticks`, `path`, `frameAt`, `step`, `delta` and the order of `differences` come from the launcher
// of vicity (GPL-3.0-or-later), launcher/src/history.ts.
import type { Run } from "./runs.ts";

/** About a second of the lap: milliseconds since the measurement began, and the times between its presents in microseconds. */
export interface Second {
  from: number;
  to: number;
  us: number[];
}

/** A frame: when it ended, in milliseconds since the measurement began, and the time since the one before it. */
export interface Frame {
  t: number;
  ms: number;
}

export interface Plot {
  /** Milliseconds from the first row's beginning to the last one's end. */
  duration: number;
  /** The longest frame, in milliseconds. */
  max: number;
  /** Unbroken lines. Nothing is drawn or joined across a second without frames, or time that no row covers. */
  lines: Frame[][];
}

export function plot(rows: readonly Second[]): Plot {
  const lines: Frame[][] = [];
  let open: Frame[] | undefined;
  let end = Number.NaN;
  let max = 0;
  const first = rows[0]?.from ?? 0;
  for (const row of rows) {
    if (row.us.length === 0) {
      open = undefined;
      continue;
    }
    if (!open || row.from !== end) lines.push((open = []));
    // The frames end with their row; what the row's clock and theirs differ by is before the first one.
    let t = row.to - first - row.us.reduce((sum, us) => sum + us, 0) / 1000;
    for (const us of row.us) {
      const ms = us / 1000;
      t += ms;
      max = Math.max(max, ms);
      open.push({ t, ms });
    }
    end = row.to;
  }
  return { duration: Math.max(0, (rows.at(-1)?.to ?? 0) - first), max, lines };
}

/** Round steps from 0 to at or over `max`, four or five of them. */
export function ticks(max: number): number[] {
  if (!(max > 0)) return [0, 1];
  const base = 10 ** Math.floor(Math.log10(max / 4));
  const step = [1, 2, 2.5, 5, 10].map((times) => times * base).find((step) => step * 5 >= max)!;
  const out = [0];
  while (out.at(-1)! < max) out.push(Number((out.length * step).toPrecision(6)));
  return out;
}

/** The lines as an SVG path in a box of `width` by `height`, 0 ms at its foot and `top` ms at its head. */
export function path({ duration, lines }: Plot, top: number, width: number, height: number): string {
  const at = ({ t, ms }: Frame) => `${((t / duration) * width).toFixed(1)} ${(height - (Math.min(ms, top) / top) * height).toFixed(1)}`;
  return lines.map((line) => (line.length === 1 ? `M${at(line[0]!)}h0` : `M${line.map(at).join("L")}`)).join("");
}

/** The frame nearest to `t` in milliseconds, or nothing in a gap. */
export function frameAt({ lines }: Plot, t: number): Frame | undefined {
  for (const line of lines) {
    const from = line[0]!.t - line[0]!.ms;
    if (t < from || t > line.at(-1)!.t) continue;
    let low = 0;
    let high = line.length - 1;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (line[middle]!.t < t) low = middle + 1;
      else high = middle;
    }
    return low > 0 && t - line[low - 1]!.t < line[low]!.t - t ? line[low - 1] : line[low];
  }
  return;
}

/** The frame `by` frames after the one at `t`, or before it, over the gaps too. From nowhere it is the first or the last. */
export function step({ lines }: Plot, t: number | undefined, by: number): Frame | undefined {
  const all = lines.flat();
  if (all.length === 0) return;
  if (t === undefined) return by > 0 ? all[0] : all.at(-1);
  const next = all.findIndex((frame) => frame.t >= t);
  const at = next < 0 ? all.length - 1 : next;
  return all[Math.max(0, Math.min(all.length - 1, at + by))];
}

/** The runs that `run` may stand beside: clean laps of the same route at the same speed. */
export function rivals(run: Run, all: readonly Run[]): Run[] {
  if (run.state !== "comparable" || !run.route || !run.figures) return [];
  return all.filter((other) => other.state === "comparable" && other.figures && other.id !== run.id && other.route === run.route && other.course === run.course);
}

/** `a` less `b`, of the figures as they are shown, with one place. */
export const delta = (a: number, b: number): number => (Math.round(a * 10) - Math.round(b * 10)) / 10;

/**
 * What two runs differ in besides their figures: `build`, `pc`, `driver`, then settings and switches by name. A switch
 * whose value is withheld differs when only one of the runs has it.
 */
export function differences(a: Run, b: Run): string[] {
  const out: string[] = [];
  if (a.engine !== b.engine || a.release !== b.release) out.push("build");
  if (a.pc !== b.pc) out.push("pc");
  if (a.driver !== b.driver) out.push("driver");
  for (const part of ["settings", "switches"] as const) {
    const keys = [...new Set([...Object.keys(a[part]), ...Object.keys(b[part])])].sort();
    out.push(...keys.filter((key) => a[part][key] !== b[part][key]));
  }
  if (a.withheld && b.withheld) {
    const [own, other] = [a.withheld, b.withheld];
    const single = [...own.filter((name) => !other.includes(name)), ...other.filter((name) => !own.includes(name))].sort();
    out.push(...single.filter((name) => !out.includes(name)));
  }
  return out;
}

/** The switches that both runs have and whose values no report tells, so nobody knows whether they are the same. */
export const uncompared = (a: Run, b: Run): string[] => (a.withheld ?? []).filter((name) => b.withheld?.includes(name));

/** Whether the reports of both runs say all that `differences` looks at. */
export const isWhole = (a: Run, b: Run): boolean => [a, b].every(({ withheld, engine, pc, driver }) => withheld?.length === 0 && engine !== null && pc !== null && driver !== null);
