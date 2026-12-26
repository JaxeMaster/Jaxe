import assert from "node:assert/strict";
import { test } from "node:test";
import "./dom.mjs";
import { switchesFor, switchValues } from "../src/areas/launch/switches.ts";
import { preview } from "../src/areas/launch/preview.ts";
import { rows, schema } from "../src/state/schema.ts";
import { choiceWith, standsFor } from "../src/state/profile.ts";

const { helpDetails } = await import("../src/shell/inspector.ts");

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
  const told = (key, values = {}) => standsFor(rows.get(key).row, { profile: { ...profile, ...values } });
  assert.equal(choiceWith("Resolution", "Profile", told("Resolution")), "Profile (1440p)");
  assert.equal(choiceWith("Resolution", "4K", told("Resolution")), "4K");
  assert.equal(choiceWith("D_texture_detail", "Profile", told("D_texture_detail")), "Profile (★ full)");
  assert.equal(told("D_upscaler_sharpening").text, "100%");
  // Values between the choices.
  assert.deepEqual(told("UpscaleQuality"), { value: undefined, text: "75%" });
  assert.deepEqual(told("D_lod_scale", { D_lod_scale: "2" }), { value: undefined, text: "2" });
  assert.deepEqual(told("D_volumetrics_quality"), { value: undefined, text: "4 (high is 2)" });
  // The game's own value is not always known, so nothing claims to know it.
  const own = told("D_grass_lod", { D_grass_lod: "game" });
  assert.deepEqual(own, { value: undefined, text: "the game's own value" });
  assert.equal(choiceWith("D_grass_lod", "Profile", own), "Profile");
  // Neither a row without that choice nor a window that knows nothing yet says anything.
  assert.equal(told("VSync", { VSync: "On" }), undefined);
  assert.equal(standsFor(rows.get("Resolution").row, undefined), undefined);
});

test("the help shows the value of the profile, now and as the default", () => {
  const boxes = (key, values = {}) => {
    const world = { values: { [key]: rows.get(key).row.base, ...values }, facts: preview.facts };
    const [list] = helpDetails({ world: () => world, settings: { editable: true } }, key);
    return list.children.map((box) => box.children.map(({ text }) => text));
  };
  const full = ["★ full", "Profile"];
  assert.deepEqual(boxes("D_texture_detail"), [["NOW", ...full], ["DEFAULT", ...full]]);
  assert.deepEqual(boxes("D_texture_detail", { D_texture_detail: "2 levels down" }), [["NOW", "2 levels down"], ["DEFAULT", ...full]]);
  assert.deepEqual(boxes("VSync"), [["NOW", "Off"], ["DEFAULT", "Off"]]);
});

test("the preview knows what the profile stands for on every setting that has it", () => {
  const { profile } = preview.facts.launch;
  const own = [...rows.values()].filter(({ row }) => row.choices.includes("Profile")).map(({ row }) => row);
  assert.deepEqual(Object.keys(profile).sort(), own.map(({ key }) => key).sort());
  const between = own.filter(({ key, choices }) => !choices.includes(profile[key])).map(({ key }) => key);
  assert.deepEqual(between.sort(), ["D_volumetrics_quality", "UpscaleQuality"]);
});
