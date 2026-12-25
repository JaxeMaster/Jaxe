import type { Area } from "../area.ts";
import { startBenchmark } from "./benchmark.ts";

export const area: Area = {
  tools: { "Start Benchmark Preset": { run: startBenchmark } },
};
