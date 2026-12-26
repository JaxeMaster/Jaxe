import { readFileSync, readdirSync } from "node:fs";

const read = (dir, end) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    if (entry.isDirectory()) return read(new URL(`${entry.name}/`, dir), end);
    return entry.name.endsWith(end) ? [readFileSync(new URL(entry.name, dir), "utf8")] : [];
  });

/** The text of every TypeScript file of the window. */
export const sources = () => read(new URL("../src/", import.meta.url), ".ts");

/** The text of every Rust file of the backend. */
export const rustSources = () => read(new URL("../src-tauri/src/", import.meta.url), ".rs");
