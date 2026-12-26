import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { setLanguage } from "../src/state/i18n.ts";
import { Element } from "./dom.mjs";

const { amount, buildText, figureRows, knownFacts, madeAt, madeText, reasonText } = await import("../src/areas/tune/runs.ts");
const { samples } = await import("../src/areas/tune/samples.ts");
const { reportView } = await import("../src/areas/tune/report.ts");
const { preview } = await import("../src/areas/tune/preview.ts");

afterEach(() => setLanguage("English"));

test("the Tune preview has finished measuring when it shows the result", async () => {
  for (const target of [60, 120]) {
    let dock;
    const stage = {
      step: (text, part) => (dock = { text, part }),
      pause: async () => {},
      ask: async ({ kind, lines }) => {
        if (kind === "info") assert.deepEqual(dock, { text: lines[0], part: 1 });
        return 0;
      },
    };
    await preview.actions.tune({ target }, { values: {}, job: (_, run) => run(stage), fact() {}, change() {} });
    assert.equal(dock.text.key, target === 60 ? "tune.kept" : "tune.closest");
  }
});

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
  assert.equal(reasonText("partial"), "The performance log does not cover the whole lap, or a row of it is damaged.");
  assert.equal(reasonText("diagnostics"), "Debug Mode, Crash data or a switch that measures or traces was on, which can slow the game down. Turn it off and run the benchmark again.");
  assert.equal(reasonText("somethingNew"), "somethingNew");
});

test("the report shows the cap as a limit, and why a run is not compared", () => {
  const clean = reportView(good);
  assert.ok(clean instanceof Element);
  assert.match(clean.text, /Comparable/);
  assert.match(clean.text, /capped at 60 fps, so no frame rate here can be above that/);
  assert.doesNotMatch(clean.text, /not compared with other runs/);
  // Once, as result.txt has another figure of that name.
  assert.equal(clean.text.split("1% low is the frame rate that 99% of the frames reach").length, 2);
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

const { delta, differences, frameAt, path, plot, rivals, step, ticks, uncompared } = await import("../src/areas/tune/chart.ts");
const { compareView } = await import("../src/areas/tune/history.ts");
const [, , , older, otherRoute, summary] = samples;

test("the chart ends each frame where its time puts it and joins nothing over a gap", () => {
  const rows = [
    { from: 5000, to: 5050, us: [20000, 30000] },
    { from: 5050, to: 5100, us: [50000] },
    { from: 5100, to: 5200, us: [] },
    { from: 5200, to: 5240, us: [10000, 30000] },
    // Time that no row covers.
    { from: 5300, to: 5310, us: [10000] },
  ];
  const drawn = plot(rows);
  assert.equal(drawn.duration, 310);
  assert.equal(drawn.max, 50);
  assert.deepEqual(drawn.lines, [
    [{ t: 20, ms: 20 }, { t: 50, ms: 30 }, { t: 100, ms: 50 }],
    [{ t: 210, ms: 10 }, { t: 240, ms: 30 }],
    [{ t: 310, ms: 10 }],
  ]);
  assert.equal(path(drawn, 50, 310, 100), "M20.0 60.0L50.0 40.0L100.0 0.0M210.0 80.0L240.0 40.0M310.0 80.0h0");
  // A frame longer than the top of the chart stays in it.
  assert.match(path(drawn, 25, 310, 100), /L100\.0 0\.0M/);
  assert.deepEqual(plot([]), { duration: 0, max: 0, lines: [] });
});

test("the chart reads the frame nearest to the pointer and none in a gap", () => {
  const drawn = plot([{ from: 0, to: 100, us: [20000, 30000, 50000] }, { from: 100, to: 200, us: [] }, { from: 200, to: 240, us: [10000, 30000] }]);
  assert.deepEqual(frameAt(drawn, 0), { t: 20, ms: 20 });
  assert.deepEqual(frameAt(drawn, 34), { t: 20, ms: 20 });
  assert.deepEqual(frameAt(drawn, 36), { t: 50, ms: 30 });
  assert.deepEqual(frameAt(drawn, 100), { t: 100, ms: 50 });
  assert.equal(frameAt(drawn, 150), undefined);
  assert.equal(frameAt(drawn, 300), undefined);
  assert.deepEqual(step(drawn, undefined, 1), { t: 20, ms: 20 });
  assert.deepEqual(step(drawn, undefined, -1), { t: 240, ms: 30 });
  // The arrow keys go over the gap, and stop at both ends.
  assert.deepEqual(step(drawn, 100, 1), { t: 210, ms: 10 });
  assert.deepEqual(step(drawn, 210, -1), { t: 100, ms: 50 });
  assert.deepEqual(step(drawn, 20, -1), { t: 20, ms: 20 });
  assert.deepEqual(step(drawn, 240, 1), { t: 240, ms: 30 });
  assert.equal(step(plot([]), undefined, 1), undefined);
});

test("the chart's steps are round and reach the longest frame", () => {
  assert.deepEqual(ticks(41.4), [0, 10, 20, 30, 40, 50]);
  assert.deepEqual(ticks(318.4), [0, 100, 200, 300, 400]);
  assert.deepEqual(ticks(16.7), [0, 5, 10, 15, 20]);
  assert.deepEqual(ticks(0), [0, 1]);
  for (const max of [0.3, 7, 99, 100, 101, 2500]) {
    const steps = ticks(max);
    assert.ok(steps.at(-1) >= max && steps.length >= 3 && steps.length <= 6, `${max}: ${steps}`);
  }
});

test("only clean runs of the same route stand beside each other", () => {
  assert.deepEqual(rivals(good, samples).map(({ id }) => id), [older.id]);
  assert.deepEqual(rivals(older, samples).map(({ id }) => id), [good.id]);
  // Not comparable, another route, or a summary alone.
  for (const run of [compiled, crashed, otherRoute, summary]) assert.deepEqual(rivals(run, samples), []);
  // A clean run of another route is not set beside this one, nor is the same route at another speed, nor a run without a route.
  const elsewhere = { ...otherRoute, state: "comparable", reasons: [] };
  assert.deepEqual(rivals(elsewhere, samples), []);
  assert.deepEqual(rivals(good, [good, elsewhere]), []);
  assert.deepEqual(rivals(good, [good, { ...older, course: "route: 12 points, 3120.5 m a lap, 1 laps, speed=80, up 30 m" }]), []);
  assert.deepEqual(rivals({ ...good, route: null }, [{ ...older, route: null }]), []);
  // Nor one whose file calls it comparable without figures.
  assert.deepEqual(rivals(good, [good, { ...older, figures: null }]), []);
  assert.deepEqual(rivals({ ...good, figures: null }, samples), []);
});

test("a comparison names the build, the driver and the settings that differ", () => {
  assert.deepEqual(differences(good, older), ["build", "driver", "RayTracing"]);
  assert.deepEqual(differences(good, good), []);
  assert.deepEqual(differences(good, { ...good, pc: "another" }), ["pc"]);
  assert.deepEqual(differences(good, { ...good, switches: { ...good.switches, JAXE_NEW: "1" } }), ["JAXE_NEW"]);
  // The difference is that of the figures as they are shown.
  assert.equal(delta(58.44, 55.97), 2.4);
  assert.equal(delta(21, 24.2), -3.2);
  assert.equal(delta(47.64, 47.56), 0);

  const view = compareView(good, older);
  const cells = view.all((element) => element.tag === "tr").map((row) => row.children.map((cell) => cell.text));
  assert.deepEqual(cells[1], ["Average", "58.4 fps", "56.0 fps", "+2.4"]);
  assert.deepEqual(cells[4], ["P99", "21.0 ms", "24.2 ms", "\u22123.2"]);
  assert.match(view.text, /The two runs differ in: build, graphics driver, RayTracing\./);
  assert.match(view.text, /a real comparison takes several runs of each/);
});

test("a comparison says that two runs are the same only when their reports leave nothing out", () => {
  const same = /Both runs have the same build, PC, graphics driver and settings\./;
  const known = /No difference in build, PC, graphics driver and settings, as far as the reports say\./;
  const beside = (own, other) => compareView({ ...good, ...own }, { ...good, id: older.id, ...other }).text;
  const all = { withheld: [] };
  assert.match(beside(all, all), same);
  assert.doesNotMatch(beside(all, all), /Not compared/);

  const list = { withheld: ["JAXE_CACHE_DIR", "JAXE_LOG"] };
  assert.doesNotMatch(beside(list, list), same);
  assert.match(beside(list, list), known);
  assert.match(beside(list, list), /Not compared, because a report keeps only the names of these switches: JAXE_CACHE_DIR, JAXE_LOG\./);
  // Only one of the two has it: that is a difference, once, whatever its value.
  assert.match(beside(list, all), /The two runs differ in: JAXE_CACHE_DIR, JAXE_LOG\./);
  assert.deepEqual(differences({ ...good, withheld: ["JAXE_SHADER_WORKERS"], switches: {} }, { ...good, withheld: [], switches: { JAXE_SHADER_WORKERS: "6" } }), ["JAXE_SHADER_WORKERS"]);
  assert.deepEqual(uncompared({ ...good, ...list }, { ...good, withheld: ["JAXE_LOG"] }), ["JAXE_LOG"]);
  // What a report does not know is not the same either.
  for (const unknown of [{ withheld: null }, { ...all, driver: null }]) {
    assert.doesNotMatch(beside(unknown, unknown), same);
    assert.match(beside(unknown, unknown), known);
  }
});

test("the preview lists its runs and has frames for those with figures", () => {
  const { runs, total } = preview.actions.history({});
  assert.equal(total, samples.length);
  assert.deepEqual(runs.map(({ state }) => state), ["comparable", "rejected", "rejected", "comparable", "rejected", "summary"]);
  const rows = preview.actions.frames({ id: good.id });
  assert.ok(rows.length > 100 && rows.every(({ from, to }) => to > from));
  assert.deepEqual(preview.actions.frames({ id: good.id }), rows);
  assert.deepEqual(preview.actions.frames({ id: summary.id }), []);
  assert.throws(() => preview.actions.frames({ id: "bench-1" }));
});
