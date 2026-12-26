// Made-up benchmarks for the preview: a clean one, one that still compiled shaders, one that lost the card, an older
// clean one of another build to compare with, one of another route, and a folder with result.txt alone.
import type { Second } from "./chart.ts";
import type { Figures, Report, Run } from "./runs.ts";

const preset = { Console: "Series X", FrameRate: "60", FsrVersion: "4.1 (FSR 4)", RayTracing: "Profile", Resolution: "1080p", UpscaleQuality: "Native", Upscaler: "FSR" };
const switches = { JAXE_CPU_BALANCED: "1", JAXE_SHADER_WORKERS: "6" };
/** Every start has some of these: folders are not for a report. */
const withheld = ["JAXE_CACHE_DIR", "JAXE_GAME_DIR"];
const route = "5d0c9a7e41b2f3886a17c0de94b5a2f1e3c7d8091a2b3c4d5e6f708192a3b4c5";

const figures = (change: Partial<Figures>): Figures => ({
  frames: 10412,
  seconds: 178.3,
  fpsAverage: 58.39,
  fpsMedian: 59.97,
  low1: 47.62,
  low01: 33.9,
  msP50: 16.675,
  msP95: 18.9,
  msP99: 21.0,
  msP999: 29.5,
  msLongest: 41.37,
  over50: 0,
  over100: 0,
  over500: 0,
  thread: "main",
  threadPct: 71.5,
  ramPeak: 6144,
  vramPeak: 7020,
  vramLeft: 3980,
  ...change,
});

const run = (id: string, change: Partial<Run>): Run => ({
  id,
  state: "comparable",
  reasons: [],
  exit: null,
  route,
  course: "route: 14 points, 3566.0 m a lap, 1 laps, speed=20, up 30 m",
  deaths: 0,
  cap: 60,
  release: "2026.12.20.3",
  engine: "3fa94c0de17b28d6a5510c9e7f4b6a8d2e1c0f9b8a7d6e5f4c3b2a1908f7e6d5",
  pc: "Ryzen 7 7800X3D | 16 threads | 32 GB RAM | Radeon RX 9070 XT RDNA4 16 GB",
  driver: "32.0.21030.2001",
  settings: preset,
  switches,
  withheld,
  shaderMisses: 0,
  pipelines: 0,
  summary: [
    "viewport check pass tracked=195 samples=195",
    "avg 58.7 fps | 1% low 49.1 | 5% low 53.6 | seconds at 58+ fps 91% | worst p99 frame 24.5 ms | 178 s | deaths 0",
    "host: preparing 4.2 ms, waiting for card 9.8 ms, process CPU 61%",
    "perf log: perf-20261224-120000.csv",
  ],
  figures: figures({}),
  hasFrames: true,
  ...change,
});

/** Newest first, as the backend lists them. */
export const samples: readonly Run[] = [
  run("bench-20261224-120000", {}),
  run("bench-20261224-113000", {
    state: "rejected",
    reasons: ["shaders"],
    shaderMisses: 214,
    pipelines: 9,
    figures: figures({ fpsAverage: 51.2, fpsMedian: 58.1, low1: 21.4, low01: 9.6, msP50: 17.2, msP95: 31.4, msP99: 46.7, msP999: 104.2, msLongest: 318.4, over50: 61, over100: 12 }),
    summary: [
      "viewport check pass tracked=195 samples=195",
      "avg 51.6 fps | 1% low 28.0 | 5% low 39.5 | seconds at 58+ fps 44% | worst p99 frame 131.0 ms | 178 s | deaths 0",
      "host: preparing 6.9 ms, waiting for card 8.1 ms, process CPU 78%",
      "This lap still compiled shaders, so it does not decide about CPU balancing. Run the benchmark again.",
      "perf log: perf-20261224-113000.csv",
    ],
  }),
  run("bench-20261223-210500", {
    state: "rejected",
    reasons: ["deviceLost", "view", "short"],
    exit: "0x887A0006",
    release: "2026.12.18.1",
    engine: "b81e07aa93c4d2f15e6a7b8c9d0e1f2a3b4c5d6e7f8091a2b3c4d5e6f7a8b9c0",
    switches: { ...switches, JAXE_CPU_BALANCED: "0" },
    figures: figures({ frames: 2380, seconds: 41.2, fpsAverage: 57.77, low1: 44.1, low01: 30.2, msLongest: 46.9, vramPeak: 10890, vramLeft: -120 }),
    summary: ["Unscored drive. The camera check failed or was missing.", "Discard this lap and check tp-log.txt.", "perf log: perf-20261223-210500.csv"],
  }),
  run("bench-20261222-193000", {
    release: "2026.12.18.1",
    engine: "b81e07aa93c4d2f15e6a7b8c9d0e1f2a3b4c5d6e7f8091a2b3c4d5e6f7a8b9c0",
    driver: "32.0.21025.1024",
    settings: { ...preset, RayTracing: "Off" },
    figures: figures({ frames: 9980, fpsAverage: 55.97, fpsMedian: 59.92, low1: 41.3, low01: 27.2, msP95: 21.3, msP99: 24.2, msP999: 36.8, msLongest: 58.4, over50: 1, threadPct: 84 }),
  }),
  run("bench-20261221-180000", {
    route: "c41d77e09a2b5f6831d0e4a7b9c2f5e8a1b3c5d7e9f1a3b5c7d9e1f3a5b7c9d1",
    course: "route: 9 points, 2210.0 m a lap, 1 laps, speed=50, up 30 m",
    figures: figures({ frames: 2590, seconds: 44.2, fpsAverage: 58.6 }),
    state: "rejected",
    reasons: ["short"],
  }),
  run("bench-20261130-221500", {
    state: "summary",
    route: null,
    course: null,
    cap: null,
    release: null,
    engine: null,
    pc: null,
    driver: null,
    settings: {},
    switches: {},
    withheld: null,
    shaderMisses: null,
    pipelines: null,
    figures: null,
    hasFrames: false,
    summary: ["viewport check pass tracked=195 samples=195", "avg 56.2 fps | 1% low 44.0 | 5% low 50.1 | seconds at 58+ fps 83% | worst p99 frame 31.0 ms | 178 s | deaths 0", "host: preparing 4.9 ms, waiting for card 9.1 ms, process CPU 66%", "perf log: <folder>"],
  }),
];

/** The frames of a sample: about a frame every 60th of a second, with slow ones as often as its figures say. The same each time. */
export function frames({ id, figures }: Run): Second[] {
  if (!figures) return [];
  let seed = [...id].reduce((sum, letter) => (sum * 31 + letter.charCodeAt(0)) >>> 0, 7);
  const random = () => (seed = (seed * 1664525 + 1013904223) >>> 0) / 2 ** 32;
  const rows: Second[] = [];
  const slow = Math.max(figures.over50 / figures.frames, 0.002);
  for (let second = 0; second < Math.floor(figures.seconds); second++) {
    const us: number[] = [];
    let left = 1_000_000;
    while (left > 12_000) {
      const spike = random() < slow ? figures.msP99 + random() * (figures.msLongest - figures.msP99) : figures.msP50 + (random() - 0.5) * 3;
      const next = Math.min(left, Math.round(spike * 1000));
      us.push(next);
      left -= next;
    }
    rows.push({ from: second * 1000, to: (second + 1) * 1000, us });
  }
  // A second the log has no frames of, as after a hang.
  if (rows.length > 40) rows[31]!.us = [];
  return rows;
}

/** What the report of a run says as text. The backend writes more. */
export const report = (run: Run): Report => ({ ...run, text: ["jaxe benchmark report", `run: ${run.id}`, ...run.summary].join("\r\n") + "\r\n" });
