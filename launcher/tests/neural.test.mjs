import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { hasAmdNr, isMissing, isQuick } from "../src/areas/neural/rules.ts";
import { availability, isChanged, offered, shown, visible } from "../src/state/rules.ts";
import { defaults, schema } from "../src/state/schema.ts";
import { choices } from "../src/state/values.ts";
import { runScript } from "../tools/powershell.mjs";

const rows = schema.pages.filter(({ key }) => key === "Neural" || key === "Frame generation").flatMap(({ key: page, sections }) => sections.flatMap((s) => s.rows.map((row) => ({ page, ...row }))));

/** Every combination of what the rules look at, with other rows left at their defaults or changed. */
function picks() {
  const list = [];
  const add = (settings, hardware, installed = []) => list.push({ settings: { ...own, ...settings }, ...hardware, installed });
  const own = Object.fromEntries(rows.map(({ key }) => [key, defaults[key]]));
  // The last choice of each row, so that a preset hides a change and shows its own.
  const changed = Object.fromEntries(rows.map(({ key, choices: all }) => [key, all.at(-1)]));
  const rdna3 = { amd: true, generation: "RDNA3" };
  for (const AmdNrQuickNr of ["Off", "On", "on", "Something else"]) {
    for (const AmdNrQuickPreset of ["Quality", "Balanced", "Low latency", "Custom", "LOW LATENCY"]) {
      for (const AmdNrRuntime of ["Off", "Auto", "Mochi (Direct D3D12 ACO)"]) {
        for (const AmdNrEnabled of ["Off", "On"]) {
          const quick = { AmdNrQuickNr, AmdNrQuickPreset, AmdNrRuntime, AmdNrEnabled };
          add(quick, rdna3);
          add({ ...changed, ...quick }, rdna3, ["suite", "xess"]);
        }
      }
    }
  }
  for (const generation of ["RDNA4", "RDNA3.5", "RDNA3", "RDNA2", "Other"]) {
    for (const amd of [true, false]) add({}, { amd, generation });
  }
  for (const FrameGen of rows.find(({ key }) => key === "FrameGen").choices) {
    for (const AmdNrFgMode of ["Off", "XeFG 2x", "FSR-FG 2x"]) {
      for (const [AmdNrEnabled, AmdNrRuntime] of [["Off", "Off"], ["On", "Off"], ["On", "Mochi (Direct D3D12 ACO)"]]) {
        for (const installed of [["suite"], ["suite", "mochi"], ["suite", "xess"], ["mochi", "xess"]]) add({ FrameGen, AmdNrFgMode, AmdNrEnabled, AmdNrRuntime }, rdna3, installed);
      }
    }
  }
  return list;
}

test("the rows, the card and the offered downloads are those of the PowerShell launcher for all picks", { timeout: 120_000 }, () => {
  const all = picks();
  const dir = mkdtempSync(join(tmpdir(), "jaxe-neural-"));
  const file = join(dir, "picks.json");
  writeFileSync(file, JSON.stringify({ rows, picks: all }));
  let theirs;
  try {
    theirs = JSON.parse(runScript(fileURLToPath(new URL("../tools/neural.ps1", import.meta.url)), ["-Release", fileURLToPath(new URL("../../release", import.meta.url)), "-Picks", file]));
  } finally {
    rmSync(dir, { recursive: true });
  }
  assert.equal(theirs.length, all.length);
  // Only they offer Native Mochi, whose download is blocked.
  const withoutIt = (choices) => choices.filter((choice) => choice !== "Native Mochi").toSorted();
  all.forEach(({ settings, amd, generation, installed }, i) => {
    const values = { ...defaults, ...settings };
    const world = { values, facts: { hardware: { isAmd: amd, generation } } };
    const { rows: old, resolved: _, ...oldPage } = theirs[i];
    const what = JSON.stringify(all[i]);
    for (const row of rows) {
      const ours = {
        visible: visible(row, world),
        enabled: availability(row, world).enabled,
        shown: shown(row, world),
        offered: offered(row, choices(row, values), world).toSorted(),
        changed: isChanged(row, world),
      };
      assert.deepEqual(ours, { ...old[row.key], offered: withoutIt(old[row.key].offered) }, `${row.key} with ${what}`);
    }
    const packages = Object.fromEntries(["suite", "mochi", "xess"].map((id) => [id, { installed: installed.includes(id) }]));
    const page = { card: hasAmdNr(values), hint: isQuick(values), help: "help.AmdNrQuickPreset", missing: isMissing(values, packages) };
    assert.deepEqual(page, oldPage, what);
  });
});

test("Native Mochi is never offered, and a saved one shows with a reason and counts as Off", () => {
  const row = rows.find(({ key }) => key === "AmdNrQuickNr");
  assert.deepEqual(row.choices, ["Off", "On"]);
  for (const facts of [{}, { hardware: { isAmd: true, generation: "RDNA4" } }]) {
    for (const AmdNrQuickNr of ["Native Mochi", "native mochi"]) {
      // Even with the runtimes turned on below, as jaxe.ps1 leaves them off with it.
      const world = { values: { ...defaults, AmdNrQuickNr, AmdNrEnabled: "On", AmdNrRuntime: "Auto" }, facts };
      assert.deepEqual(offered(row, choices(row, world.values), world), ["Off", "On"]);
      assert.deepEqual(availability(row, world), { enabled: true, why: "neural.nativeGone" });
      // Not as Off, which nobody could pick then.
      assert.deepEqual([shown(row, world), isChanged(row, world)], ["Native Mochi", true]);
      assert.equal(hasAmdNr(world.values), false);
      assert.equal(isMissing(world.values, { suite: { installed: false }, mochi: { installed: false }, xess: { installed: false } }), false);
      assert.deepEqual(rows.filter((r) => r.page === "Neural" && visible(r, world)).map(({ key }) => key), ["AmdNrQuickNr"]);
    }
  }
});
