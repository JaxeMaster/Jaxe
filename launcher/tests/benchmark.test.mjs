import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { setLanguage } from "../src/state/i18n.ts";
import { Element } from "./dom.mjs";

const { amount, buildText, figureRows, knownFacts, madeAt, madeText, reasonText } = await import("../src/areas/tune/runs.ts");
const { samples } = await import("../src/areas/tune/samples.ts");
const { reportView } = await import("../src/areas/tune/report.ts");
const { preview } = await import("../src/areas/tune/preview.ts");

afterEach(() => setLanguage("English"));

const [good, compiled, crashed] = samples;
const texts = (view, tag) => view.all((element) => element.tag === tag).map((element) => element.text);

test("a run is named by the time in its folder's name, and by the name when that has none", () => {
  assert.deepEqual(madeAt("bench-20261224-120501"), new Date(2026, 11, 24, 12, 5, 1));
  assert.equal(madeAt("bench-20260231-120000"), undefined);
  assert.equal(madeAt("bench-01"), undefined);
  assert.equal(madeText("bench-01"), "bench-01");
  assert.match(madeText("bench-20261224-120501"), /2026/);
});

test("the figures are written as the language writes numbers", async () => {
  const rows = figureRows(good.figures);
  assert.deepEqual(rows.map(({ group }) => group), ["Frame rate", "Frame time", "Slow frames"]);
  assert.deepEqual(rows[0].cells, [["Average", "58.4 fps"], ["Median", "60.0 fps"], ["1% low", "47.6 fps"], ["0.1% low", "33.9 fps"]]);
  assert.deepEqual(rows[1].cells, [["P50", "16.7 ms"], ["P95", "18.9 ms"], ["P99", "21.0 ms"], ["Longest", "41.4 ms"]]);
  assert.deepEqual(rows[2].cells, [["50 ms or longer", "0"], ["100 ms or longer", "0"], ["500 ms or longer", "0"], ["Measured", "10,412 frames in 178.3 s"]]);
  await setLanguage("Deutsch");
  assert.equal(amount(1234.56), "1.234,6");
  assert.deepEqual(figureRows(good.figures)[0].cells[0], ["Durchschnitt", "58,4 fps"]);
});

test("a report leaves out what the log did not have, and names a build without a release", () => {
  const facts = Object.fromEntries(knownFacts(good));
  assert.equal(facts.Build, "2026.12.20.3, engine 3fa94c0de17b");
  assert.equal(facts["Shaders during the lap"], "none compiled");
  assert.equal(facts["Busiest thread"], "main, 72% of one core");
  assert.equal(facts.Memory, "game 6,144 MiB at most, card 7,020 MiB at most, at least 3,980 MiB of the card's budget left");
  assert.equal(facts["Exit code"], undefined);
  assert.equal(Object.fromEntries(knownFacts(compiled))["Shaders during the lap"], "214 compiled, up to 9 pipelines in the making at once");
  assert.equal(Object.fromEntries(knownFacts(crashed))["Exit code"], "0x887A0006");
  const old = { ...good, state: "summary", figures: null, release: null, engine: null, pc: null, driver: null, route: null, shaderMisses: null, pipelines: null };
  assert.deepEqual(knownFacts(old), [["Build", "unknown, engine unknown"]]);
  assert.equal(buildText({ release: "2026.12.20.3", engine: null }), "2026.12.20.3, engine unknown");
});

test("a reason this launcher does not know is shown as it came", () => {
  assert.equal(reasonText("shaders"), "Shaders were still compiled during the lap, which slows it down. Run the benchmark again.");
  assert.equal(reasonText("somethingNew"), "somethingNew");
});

test("the report shows the cap as a limit, and why a run is not compared", () => {
  const clean = reportView(good);
  assert.ok(clean instanceof Element);
  assert.match(clean.text, /Comparable/);
  assert.match(clean.text, /capped at 60 fps, so no frame rate here can be above that/);
  assert.doesNotMatch(clean.text, /not compared with other runs/);
  assert.equal(texts(clean, "b").filter((text) => / fps$/.test(text)).length, 4);

  const cold = reportView(compiled);
  assert.match(cold.text, /Not comparable/);
  assert.deepEqual(texts(cold.all((element) => element.className === "tune-why")[0], "li"), [reasonText("shaders")]);
  // Its figures are still there to look at.
  assert.match(cold.text, /51\.2 fps/);

  const lost = reportView(crashed);
  assert.deepEqual(texts(lost.all((element) => element.className === "tune-why")[0], "li"), ["deviceLost", "view", "short"].map(reasonText));
  assert.match(lost.text, /The graphics card was lost during the run/);

  const none = reportView({ ...crashed, figures: null, cap: 60 });
  assert.match(none.text, /No frame of the lap was measured\./);
  assert.doesNotMatch(none.text, /capped at/);
});

test("the preview answers for its samples only, with a text to copy", () => {
  const report = preview.actions.report({ id: good.id });
  assert.equal(report.id, good.id);
  assert.match(report.text, /^jaxe benchmark report\r\n/);
  assert.throws(() => preview.actions.report({ id: "bench-1" }));
});
