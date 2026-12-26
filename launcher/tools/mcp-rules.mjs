// What the window makes of settings, for the test of src-tauri/src/mcp/tools/rules/parity.rs: reads
// [{ values, hardware, engine }] as JSON and writes, for each of them, every row as
// [key, visible, enabled, shown, offered, changed], and once what picking each choice saves.
import { readFileSync, writeFileSync } from "node:fs";
import { availability, isChanged, offered, shown, visible } from "../src/state/rules.ts";
import { defaults, rows } from "../src/state/schema.ts";
import { changesFor, choices, picked } from "../src/state/values.ts";

const all = [...rows.values()].map(({ row }) => row);
const worlds = JSON.parse(readFileSync(0, "utf8")).map(({ values, ...facts }) => {
  const world = { values, facts };
  return all.map((row) => [
    row.key,
    visible(row, world),
    availability(row, world).enabled,
    shown(row, world),
    offered(row, choices(row, values), world),
    isChanged(row, world),
  ]);
});
const saves = all.flatMap((row) => row.choices.map((choice) => [row.key, choice, changesFor(row, choice), picked(row, choice, defaults)]));
writeFileSync(1, JSON.stringify({ worlds, saves }));
