// Made-up benchmarks for the preview: a clean one, one that still compiled shaders, one that crashed.
import type { Figures, Report, Run } from "./runs.ts";

const preset = { Console: "Series X", FrameRate: "60", FsrVersion: "4.1 (FSR 4)", RayTracing: "Profile", Resolution: "1080p", UpscaleQuality: "Native", Upscaler: "FSR" };
const switches = { JAXE_CPU_BALANCED: "1", JAXE_SHADER_WORKERS: "6" };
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
];

/** What the report of a run says as text. The backend writes more. */
export const report = (run: Run): Report => ({ ...run, text: ["jaxe benchmark report", `run: ${run.id}`, ...run.summary].join("\r\n") + "\r\n" });
