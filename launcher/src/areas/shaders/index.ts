// Shaders and the pipeline cache. The Rust side is src-tauri/src/shaders.
import type { Area } from "../area.ts";
import { openStorage } from "./storage.ts";

export const area: Area = {
  tools: {
    "Compile Shaders": { run: (app) => app.job("shaders.compile") },
    "Shader Archive": { run: (app) => app.job("shaders.archive") },
    "Update Shaders": { run: (app) => app.job("shaders.update") },
    "Install Local Shaders": { run: (app) => app.job("shaders.install") },
    "Roll Back Shaders": { run: (app) => app.job("shaders.rollback") },
    "Cache Storage": { run: openStorage },
    "Repair Pipelines": { run: (app) => app.job("shaders.repair") },
    "Fix Shaders": { run: (app) => app.job("shaders.reset") },
    "Shader Cache Folder": { run: (app) => app.job("shaders.folder") },
  },
};
