import type { Area } from "../area.ts";
import { startBenchmark } from "./benchmark.ts";
import { historyButton } from "./history.ts";

export const area: Area = {
  tools: { "Start Benchmark Preset": { run: startBenchmark } },
  actions: { Tools: (app) => [historyButton(app)] },
};
