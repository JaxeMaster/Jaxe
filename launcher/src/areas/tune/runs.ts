// What the window knows of a benchmark that ran, and how its figures are written. No DOM here, so Node tests it as it
// is. The shapes are the backend's (src-tauri/src/tune/report.rs).
import { languageTag, t } from "../../state/i18n.ts";

/** Frame rates in frames a second, times in milliseconds, memory in MiB. */
export interface Figures {
  frames: number;
  seconds: number;
  fpsAverage: number;
  fpsMedian: number;
  low1: number;
  low01: number;
  msP50: number;
  msP95: number;
  msP99: number;
  msP999: number;
  msLongest: number;
  over50: number;
  over100: number;
  over500: number;
  thread: string | null;
  threadPct: number | null;
  ramPeak: number | null;
  vramPeak: number | null;
  vramLeft: number | null;
}

export interface Run {
  /** The folder's name, `bench-yyyyMMdd-HHmmss`. All the window has of where it is. */
  id: string;
  state: "comparable" | "rejected" | "summary";
  /** Why it is not compared, by code. */
  reasons: string[];
  exit: string | null;
  route: string | null;
  /** The engine's line about the way: its length, the laps, the speed. */
  course: string | null;
  deaths: number;
  /** The frame rate it was capped at. */
  cap: number | null;
  release: string | null;
  /** The engine's SHA-256. */
  engine: string | null;
  pc: string | null;
  driver: string | null;
  settings: Record<string, string>;
  switches: Record<string, string>;
  /** The names of the switches whose value the report does not have. `null` when the switches are not known. */
  withheld: string[] | null;
  shaderMisses: number | null;
  pipelines: number | null;
  /** The lines of result.txt. */
  summary: string[];
  figures: Figures | null;
  hasFrames: boolean;
}

/** A run with its report as text, to copy. */
export interface Report extends Run {
  text: string;
}

const reasons: Record<string, string> = {
  deviceLost: "tune.report.reason.deviceLost",
  crashed: "tune.report.reason.crashed",
  late: "tune.report.reason.late",
  view: "tune.report.reason.view",
  deaths: "tune.report.reason.deaths",
  unfinished: "tune.report.reason.unfinished",
  noLog: "tune.report.reason.noLog",
  noFrames: "tune.report.reason.noFrames",
  partial: "tune.report.reason.partial",
  short: "tune.report.reason.short",
  shaders: "tune.report.reason.shaders",
  diagnostics: "tune.report.reason.diagnostics",
  noRoute: "tune.report.reason.noRoute",
  unscored: "tune.report.reason.unscored",
};

/** Why a run is not compared. A code this launcher does not know is shown as it is. */
export const reasonText = (code: string): string => (reasons[code] ? t(reasons[code]) : code);

/** When the run began, from its folder's name. `undefined` for a name without a time. */
export function madeAt(id: string): Date | undefined {
  const found = /^bench-(\d{4})(\d\d)(\d\d)-(\d\d)(\d\d)(\d\d)/.exec(id);
  if (!found) return;
  const [year, month, day, hour, minute, second] = found.slice(1).map(Number) as [number, number, number, number, number, number];
  const date = new Date(year, month - 1, day, hour, minute, second);
  // 31 February is no day.
  return date.getMonth() === month - 1 && date.getDate() === day && date.getHours() === hour ? date : undefined;
}

/** The run's day and time as the language writes them, or its folder's name. */
export const madeText = (id: string): string => madeAt(id)?.toLocaleString(languageTag(), { dateStyle: "medium", timeStyle: "short" }) ?? id;

/** A number with this many places, as the language writes it. */
export const amount = (value: number, places = 1): string => value.toLocaleString(languageTag(), { minimumFractionDigits: places, maximumFractionDigits: places });

/** The release and the beginning of the engine's hash. */
export function buildText({ release, engine }: Pick<Run, "release" | "engine">): string {
  return t("tune.report.buildValue", release ?? t("tune.report.unknown"), engine ? engine.slice(0, 12) : t("tune.report.unknown"));
}

/** The names of the figures a report shows, each with its value: frame rates, frame times, then counts. */
export function figureRows(f: Figures): { group: string; cells: [name: string, value: string][] }[] {
  const fps = (value: number) => t("tune.report.fps", amount(value));
  const ms = (value: number) => t("tune.report.ms", amount(value));
  return [
    {
      group: t("tune.report.frameRate"),
      cells: [
        [t("tune.report.average"), fps(f.fpsAverage)],
        [t("tune.report.median"), fps(f.fpsMedian)],
        [t("tune.report.low1"), fps(f.low1)],
        [t("tune.report.low01"), fps(f.low01)],
      ],
    },
    {
      group: t("tune.report.frameTime"),
      cells: [
        ["P50", ms(f.msP50)],
        ["P95", ms(f.msP95)],
        ["P99", ms(f.msP99)],
        [t("tune.report.longest"), ms(f.msLongest)],
      ],
    },
    {
      group: t("tune.report.slow"),
      cells: [
        [t("tune.report.over", 50), amount(f.over50, 0)],
        [t("tune.report.over", 100), amount(f.over100, 0)],
        [t("tune.report.over", 500), amount(f.over500, 0)],
        [t("tune.report.measured"), t("tune.report.measuredValue", amount(f.frames, 0), amount(f.seconds))],
      ],
    },
  ];
}

/** What else a report knows, by name. Without what the log did not have. */
export function knownFacts(run: Run): [name: string, value: string][] {
  const f = run.figures;
  const mib = (value: number) => amount(Math.max(0, value), 0);
  const memory = [
    f?.ramPeak != null && t("tune.report.ram", mib(f.ramPeak)),
    f?.vramPeak != null && t("tune.report.vram", mib(f.vramPeak)),
    f?.vramLeft != null && t("tune.report.vramLeft", mib(f.vramLeft)),
  ].filter((text) => text !== false);
  const compiled = (run.shaderMisses ?? 0) > 0 || (run.pipelines ?? 0) > 0;
  const facts: [string, string | false | null | undefined][] = [
    [t("tune.report.build"), buildText(run)],
    [t("tune.report.pc"), run.pc],
    [t("tune.report.driver"), run.driver],
    [t("tune.report.route"), run.route?.slice(0, 12)],
    [t("tune.report.shaders"), run.shaderMisses == null && run.pipelines == null ? null : compiled ? t("tune.report.shadersSome", run.shaderMisses ?? 0, run.pipelines ?? 0) : t("tune.report.shadersNone")],
    [t("tune.report.thread"), f?.thread != null && f.threadPct != null && t("tune.report.threadValue", f.thread, amount(f.threadPct, 0))],
    [t("tune.report.memory"), memory.length > 0 && memory.join(", ")],
    [t("tune.report.exit"), run.exit],
  ];
  return facts.filter((fact): fact is [string, string] => typeof fact[1] === "string" && fact[1] !== "");
}
