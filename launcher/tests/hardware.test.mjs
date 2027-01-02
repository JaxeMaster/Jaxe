import assert from "node:assert/strict";
import { test } from "node:test";
import { driveText } from "../src/areas/hardware/drives.ts";
import { rules } from "../src/areas/hardware/rules.ts";
import { setLanguage } from "../src/state/i18n.ts";
import { availability, isChanged, resets, shown, visible } from "../src/state/rules.ts";
import { defaults, rows, schema } from "../src/state/schema.ts";

const row = (key) => rows.get(key).row;
const newest = { old: false, lens: true, flare: true };
const older = { old: true, lens: false, flare: false };
const world = (values, engine) => ({ values: { ...defaults, ...values }, facts: { engine } });

test("the shader optimizer is off while Auto runs the older engine, and on with a newer one", () => {
  const optimizer = row("ShaderOptimizer");
  assert.deepEqual(availability(optimizer, world({ Engine: "Auto" }, older)), { enabled: false, why: "probe.newest", resets: true });
  assert.equal(availability(optimizer, world({ Engine: "Auto" }, newest)).enabled, true);
  assert.equal(availability(optimizer, world({ Engine: "Newest", Extra: "JAXE_PROBE_OPT=1" }, newest)).why, "probe.override");
});

test("Ultra reflections show High global illumination and keep the saved pick", () => {
  const light = row("D_global_illumination_quality");
  const ultra = world({ D_reflection_quality: "Ultra", D_global_illumination_quality: "low" }, newest);
  assert.deepEqual(availability(light, ultra), { enabled: false });
  assert.equal(shown(light, ultra), "★ high");
  assert.equal(ultra.values.D_global_illumination_quality, "low");
  assert.equal(isChanged(light, ultra), true);

  for (const free of [world({ ...ultra.values }, older), world({ ...ultra.values }, undefined), world({ ...ultra.values, D_reflection_quality: "high" }, newest)]) {
    assert.equal(availability(light, free).enabled, true);
    assert.equal(shown(light, free), "low");
  }
});

test("lens effects say what they need, and do not count while the engine cannot do them", () => {
  const lens = row("LensEffects");
  const soft = (engine, values = {}) => world({ LensEffects: "Soft", ...values }, engine);
  assert.deepEqual(availability(lens, soft(older)), { enabled: false, why: "hardware.lensNewest", resets: true });
  assert.deepEqual(availability(lens, soft({ ...newest, lens: false })), { enabled: false, why: "hardware.lensUpdate", resets: true });
  assert.deepEqual(availability(lens, soft(newest, { Engine: "RX 6000 build" })), { enabled: false, why: "hardware.lensNewest", resets: true });
  assert.equal(isChanged(lens, soft(older)), false);
  assert.equal(isChanged(lens, soft(newest)), true);

  assert.equal(availability(lens, soft(newest)).why, "lens.soft");
  assert.equal(availability(lens, soft(newest, { LensEffects: "custom" })).why, "lens.custom");
  assert.equal(availability(lens, soft(newest, { Extra: "A=1; jaxe_soft_bloom=0" })).why, "lens.override");
  assert.equal(availability(lens, world({}, newest)).why, undefined);
});

test("a row that does nothing now can still go back to its default, except a locked one", () => {
  assert.equal(resets(row("LensEffects"), world({ LensEffects: "Soft" }, older)), true);
  assert.equal(resets(row("LensEffects"), world({}, older)), false, "it has its default");
  assert.equal(resets(row("ShaderOptimizer"), world({ ShaderOptimizer: "PLACE" }, older)), true);
  const ultra = { D_reflection_quality: "Ultra", D_global_illumination_quality: "low" };
  assert.equal(resets(row("D_global_illumination_quality"), world(ultra, newest)), false);
  assert.equal(resets(row("D_global_illumination_quality"), world({ ...ultra, D_reflection_quality: "high" }, newest)), true);
  assert.equal(resets(row("Theme"), world({ Theme: "Purple" }, newest)), false);
});

test("the custom lens rows are there only for Custom, the flare row only for an engine that knows it", () => {
  const custom = { LensEffects: "Custom", GhostStrength: "50%" };
  assert.equal(visible(row("GhostStrength"), world(custom, newest)), true);
  assert.equal(isChanged(row("GhostStrength"), world(custom, newest)), true);
  assert.equal(visible(row("GhostStrength"), world(custom, older)), false);
  assert.equal(visible(row("GhostStrength"), world({ ...custom, LensEffects: "Soft" }, newest)), false);
  assert.equal(visible(row("D_lens_flare_intensity"), world({}, newest)), true);
  assert.equal(visible(row("D_lens_flare_intensity"), world({}, older)), false);
  assert.equal(visible(row("D_lens_flare_intensity"), world({ Engine: "rx 6000 build" }, newest)), false);
});

test("before the engine is known no row is locked or hidden for it", () => {
  for (const { row: any } of rows.values()) {
    const start = world({}, undefined);
    assert.notEqual(rules.availability(any, start)?.enabled, false, any.key);
    if (!/^(Starburst|Ghost|Lens(Bloom|Precision|Exposure))/.test(any.key)) assert.notEqual(rules.visible(any, start), false, any.key);
  }
});

test("a drive's line has its name and its free space in every language", async () => {
  const drive = { id: "D:", name: "D: $& {1}", freeGb: 212, windows: false };
  for (const { name } of schema.languages) {
    await setLanguage(name);
    const line = driveText(drive);
    assert.ok(line.includes(drive.name) && line.includes("212") && !line.includes("N0"), `${name}: ${line}`);
  }
  await setLanguage("English");
});

test("Auto shows the selected support without replacing Custom settings", () => {
  const ram = row("PackRam");
  const auto = world({ SupportPack: "Auto", PackRam: "Off" }, newest);
  auto.facts.launch = { support: ["ram"] };
  assert.equal(availability(ram, auto).enabled, false);
  assert.equal(shown(ram, auto), "On");
  assert.equal(auto.values.PackRam, "Off");
  assert.equal(isChanged(ram, auto), false);
  const own = world({ SupportPack: "Custom", PackRam: "On" }, newest);
  assert.equal(availability(ram, own).enabled, true);
  assert.equal(shown(ram, own), "On");
  assert.equal(shown(ram, world({ SupportPack: "Off", PackRam: "On" }, newest)), "Off");
});
