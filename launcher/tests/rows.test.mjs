// The rows of all settings pages against the PowerShell launcher's own code, which tools/rows.ps1 works like a player:
// every choice of every row, what it shows, saves and moves along, how it reads, and the sliders.
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { before, test } from "node:test";
import { fileURLToPath } from "node:url";
import { choiceText, setLanguage } from "../src/state/i18n.ts";
import * as rules from "../src/state/rules.ts";
import { defaults, rows, schema } from "../src/state/schema.ts";
import { slide } from "../src/state/slide.ts";
import { GONE, picked, resetChanges, shown } from "../src/state/values.ts";
import { runScript } from "../tools/powershell.mjs";

const row = (key) => rows.get(key).row;
const inPages = (...pages) => [...rows.values()].filter(({ page }) => pages.includes(page.key)).map(({ row: own }) => own);

/** Always the same numbers from 0 up to `end`. */
function dice(seed) {
  let state = seed;
  return (end) => {
    state = (Math.imul(state, 1103515245) + 12345) >>> 0;
    return (state >>> 8) % end;
  };
}

/** Situations with a dozen settings changed each, some spelled another way, as a hand or an older version leaves them. */
function situations(count) {
  const next = dice(7);
  const list = inPages("Graphics", "Detail", "Frame generation", "Frame warp", "Controls", "System").filter(({ kind, key }) => kind !== "text" && key !== "Language");
  const spell = [(text) => text, (text) => text, (text) => text.toLowerCase(), (text) => text.replace(/^★ /, ""), () => "no such choice"];
  return Array.from({ length: count }, (_, i) => {
    const set = {};
    for (let n = 0; n < 12; n++) {
      const { key, choices: all } = list[next(list.length)];
      set[key] = spell[next(spell.length)](all[next(all.length)]);
    }
    if (i % 5 === 1) set.Ultrawide = schema.ultrawide.at(-1);
    if (i % 5 === 2) set.Extra = "JAXE_A=1; jaxe_probe_opt=0";
    if (i % 5 === 3) set.StreamBudget = "1650";
    return { set, old: next(3) === 0, flare: next(3) > 0, starburst: next(3) > 0 };
  });
}

let theirs;
before(() => {
  const dir = mkdtempSync(join(tmpdir(), "jaxe-rows-"));
  try {
    const [out, states] = [join(dir, "out.json"), join(dir, "states.json")];
    writeFileSync(states, JSON.stringify(situations(40)));
    const path = (name) => fileURLToPath(new URL(`../${name}`, import.meta.url));
    runScript(path("tools/rows.ps1"), ["-Release", path("../release"), "-Out", out, "-States", states]);
    theirs = JSON.parse(readFileSync(out, "utf8"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, { timeout: 300_000 });

const differences = (list) => assert.deepEqual(list.filter(({ ours, real }) => JSON.stringify(ours) !== JSON.stringify(real)).slice(0, 12), []);
const sorted = (changes) => Object.fromEntries(Object.entries(changes).sort());

test("every saved spelling shows as the same choice", () => {
  assert.ok(theirs.shown.length > 1000);
  differences(theirs.shown.map(([key, value, real]) => ({ key, value, ours: shown(row(key), { ...defaults, [key]: value }), real })));
});

test("every pick saves the same values, also those of the rows that go with it", () => {
  for (const { values, picks } of theirs.starts) {
    assert.ok(picks.length > 300);
    differences(
      picks.map(({ key, choice, changes }) => {
        const ours = Object.fromEntries(Object.entries(picked(row(key), choice, values)).filter(([name, value]) => values[name] !== value));
        return { key, choice, ours: sorted(ours), real: sorted(changes) };
      }),
    );
  }
});

test("Reset tab saves the same values, except that it also turns an ultrawide size off", () => {
  assert.deepEqual(theirs.resets.map(({ page }) => page), schema.pages.filter(({ settings }) => settings).map(({ key }) => key));
  for (const { page, values, changes } of theirs.resets) {
    assert.notEqual(values.Ultrawide, "Off");
    // jaxe.ps1 keeps the size there, so the row still shows it after the reset.
    assert.equal("Ultrawide" in changes, false);
    const ours = Object.entries(resetChanges(inPages(page).filter(({ kind }) => kind !== "text"))).filter(([name, value]) => values[name] !== value);
    const real = page === "Graphics" ? { ...changes, Ultrawide: "Off" } : changes;
    assert.deepEqual(Object.fromEntries(ours), real, page);
  }
});

test("a slider goes to and from the profile the same way", () => {
  assert.equal(theirs.sliders.length, inPages(...schema.pages.map(({ key }) => key)).filter(({ kind }) => kind === "slider").length);
  for (const { key, button, steps } of theirs.sliders) {
    const own = slide(key, row(key).choices);
    assert.equal(own.follows, button, key);
    let value = row(key).choices[0];
    own.show(value);
    for (const [act, ...real] of steps) {
      if (act === "press") value = own.toggled();
      if (act === "grab") value = own.touched() ?? value;
      if (act === "end") value = own.steps.at(-1);
      own.show(value);
      assert.deepEqual([value, String(own.at()), choiceText(key, value)], real, `${key}: ${act}`);
    }
  }
});

test("every choice reads the same, in English and in another language", async () => {
  for (const language of new Set(theirs.texts.map(([name]) => name))) {
    await setLanguage(language);
    differences(theirs.texts.filter(([name, , choice]) => name === language && choice !== GONE).map(([, key, choice, real]) => ({ language, key, choice, ours: choiceText(key, choice), real })));
  }
  await setLanguage("English");
});

test("the same rows are there, can be used and count as changed in mixed situations", () => {
  assert.equal(theirs.situations.length, 40);
  const states = situations(40);
  const list = theirs.situations.flatMap(({ set, rows: real }, i) => {
    const { old, flare, starburst } = states[i];
    const world = { values: { ...defaults, Extra: "", ...set }, facts: { engine: { old, flare, lens: starburst } } };
    return Object.entries(real)
      .map(([key, { value, enabled, visible: there, changed }]) => ({
        key,
        set,
        ours: [rules.shown(row(key), world), rules.availability(row(key), world).enabled, rules.visible(row(key), world), rules.isChanged(row(key), world)],
        // There an ultrawide size counts only until the launcher is opened again.
        real: [value, enabled, there, changed || (key === "Resolution" && !!set.Ultrawide)],
      }));
  });
  assert.ok(list.some(({ real }) => !real[1]) && list.some(({ real }) => real[3]));
  differences(list);
});

test("the last explicit upscaler or TAA pick resolves only incompatible choices", () => {
  for (const Upscaler of ["FSR", "XeSS"]) {
    for (const Taa of ["Native TAA (no upscaler)", "Off"]) {
      const values = { Upscaler, Taa, FrameGen: "Off" };
      assert.deepEqual(picked(row("Upscaler"), Upscaler, values), { Upscaler, Taa: "Default" });
      assert.deepEqual(picked(row("Taa"), Taa, values), { Taa, Upscaler: "Off" });
      assert.deepEqual(picked(row("Taa"), Taa, { ...values, FrameGen: "FSR 2x" }), { Taa });
      assert.deepEqual(picked(row("Upscaler"), Upscaler, { Taa: "On (TAA 2)" }), { Upscaler });
      assert.deepEqual(picked(row("FrameRate"), "60", values), { FrameRate: "60" });
    }
  }
});
