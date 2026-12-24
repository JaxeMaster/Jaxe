import { readFileSync, readdirSync } from "node:fs";

/** The text of every TypeScript file of the window. */
export function sources(dir = new URL("../src/", import.meta.url)) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    if (entry.isDirectory()) return sources(new URL(`${entry.name}/`, dir));
    return entry.name.endsWith(".ts") ? [readFileSync(new URL(entry.name, dir), "utf8")] : [];
  });
}
