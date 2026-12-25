import assert from "node:assert/strict";
import { test } from "node:test";
import { switchesFor, switchValues } from "../src/areas/launch/switches.ts";
import { preview } from "../src/areas/launch/preview.ts";
import { rows, schema } from "../src/state/schema.ts";
import { choiceWith, standsFor } from "../src/state/profile.ts";

const launch = (stock, active) => ({ summary: "", stock, active, hardware: [] });
const entry = (name) => schema.switches.find((entry) => entry.name === name);

test("a switch the launcher leaves out shows what the engine does without it", () => {
  const antiLag = entry("JAXE_ANTILAG2");
  assert.equal(antiLag.unset, "0");
  assert.deepEqual(switchValues(antiLag, launch({ JAXE_ANTILAG2: "1" }, {})), { stock: "1", active: "0", changed: true });
  assert.deepEqual(switchValues(antiLag, launch({}, { JAXE_ANTILAG2: "0" })), { stock: "0", active: "0", changed: false });
});

test("a switch whose default depends on the card shows as not set", () => {
  const scale = entry("JAXE_UPSCALER_SCALE");
  assert.deepEqual(switchValues(scale, launch({}, {})), { stock: undefined, active: undefined, changed: false });
  assert.deepEqual(switchValues(scale, launch({}, { JAXE_UPSCALER_SCALE: "0.5" })), { stock: undefined, active: "0.5", changed: true });
});

test("the guide lists the Polaris switch first, and only for such a card", () => {
  const names = (generation) => switchesFor(generation).map(({ name }) => name);
  assert.equal(names("Polaris")[0], "JAXE_POLARIS_AUTO");
  assert.equal(names("Polaris").length, schema.switches.length);
  for (const other of ["RDNA4", "RDNA3.5", "RDNA3", "RDNA2", "Other", undefined]) assert.deepEqual(names(other), names("Polaris").slice(1), other);
});

test("another case of the same value is no change", () => {
  const theme = entry("JAXE_THEME");
  assert.equal(switchValues(theme, launch({ JAXE_THEME: "red" }, { JAXE_THEME: "Red" })).changed, false);
});

test("the preview's guide shows a switch once it is inserted", () => {
  let shown;
  preview.refresh({ values: { Extra: "JAXE_FEED_DIRECT=0; JAXE_CORES=free;" }, fact: (name, value) => (shown = { name, value }) });
  assert.equal(shown.name, "launch");
  assert.equal(shown.value.active.JAXE_FEED_DIRECT, "0");
  assert.equal(shown.value.active.JAXE_CORES, "free");
  assert.equal(shown.value.stock.JAXE_FEED_DIRECT, "1");
  const known = new Set(schema.switches.map(({ name }) => name));
  const names = [...Object.keys(shown.value.stock), ...Object.keys(shown.value.active), ...shown.value.hardware];
  assert.deepEqual(names.filter((name) => !known.has(name)), []);
});

test("a setting on the profile says what that is, in the words of its own choices", () => {
  const { profile } = preview.facts.launch;
  const told = (key, values = {}) => standsFor(rows.get(key).row, { profile: { console: "Series S", values: { ...profile.values, ...values } } });
  assert.equal(choiceWith("Resolution", "Profile", told("Resolution")), "Profile (1440p)");
  assert.equal(choiceWith("Resolution", "4K", told("Resolution")), "4K");
  assert.equal(told("D_upscaler_sharpening").text, "100%");
  // The game's own value is not known here, so nothing claims to know it.
  const own = told("D_grass_lod");
  assert.deepEqual([own.value, own.text], [undefined, "Series S value"]);
  assert.equal(choiceWith("D_grass_lod", "Profile", own), "Profile");
  assert.match(own.about, /F10/);
  assert.match(told("UpscaleQuality").about, /fits your monitor/);
  // Neither a row without that choice nor a window that knows nothing yet says anything.
  assert.equal(told("VSync", { VSync: "On" }), undefined);
  assert.equal(standsFor(rows.get("Resolution").row, undefined), undefined);
});

test("the preview knows what the profile stands for on every setting that has it", () => {
  const { values } = preview.facts.launch.profile;
  const own = [...rows.values()].filter(({ row }) => row.choices.includes("Profile")).map(({ row }) => row);
  assert.deepEqual(Object.keys(values).sort(), own.map(({ key }) => key).sort());
  for (const { key, choices } of own) assert.ok([...choices, "console", "monitor"].includes(values[key]), key);
});
