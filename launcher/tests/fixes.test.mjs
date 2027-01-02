import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { heaps, preview } from "../src/areas/fixes/preview.ts";
import { fixAbout, fixCount, fixState, flickerText, flickerTip, flickerTitle, heapAbout, heapState } from "../src/areas/fixes/texts.ts";
import { has, setLanguage, t } from "../src/state/i18n.ts";
import { defaults, schema } from "../src/state/schema.ts";

afterEach(() => setLanguage("English"));

const card = { mode: "Auto", generation: "RDNA4", console: "Series X", state: "base", action: "moving", acts: ["try"], key: "v1", news: false };

test("the flicker card names the setup only when there is a test for it, and says what the test changes", () => {
  assert.equal(flickerTitle(card), "Flicker protection  ·  RDNA4  ·  Series X");
  assert.equal(flickerText(card), `${t("shadow.base")}  ${t("shadow.moving")}`);
  const off = { ...card, generation: null, console: null, state: "disabled", action: null };
  assert.equal(flickerTitle(off), "Flicker protection");
  assert.equal(flickerText(off), t("shadow.disabled"));
});

test("every state, change and button of the flicker card has a text", () => {
  // The names in src-tauri/src/fixes/flicker.rs, which its test compares with the PowerShell launcher.
  const states = ["disabled", "unavailable", "base", "tested", "detected", "trial", "saved", "forcing"];
  const others = ["gi", "reset", "sun", "both", "moving", "Auto", "Off", "Aggressive", "try", "keep", "cancel", "undo"];
  assert.deepEqual([...states, ...others].filter((name) => !has(`shadow.${name}`)), []);
});

test("the last game is only spoken of when it gave a reason to look at the Fixes page", () => {
  assert.equal(flickerTip({}), undefined);
  assert.equal(flickerTip({ flicker: card }), undefined);
  assert.equal(flickerTip({ flicker: { ...card, state: "detected", news: true } }), "Possible flicker in the last game.  Fixes → Flicker protection");
});

test("a fix that overrides the player's own switches names them", () => {
  const row = { key: "radeonLighting", state: "on", ignored: ["JAXE_A", "JAXE_B"] };
  assert.equal(fixAbout("radeonLighting", row), `${t("fix.radeonLighting.desc")} The fix ignores JAXE_A, JAXE_B.`);
  assert.equal(fixAbout("radeonLighting", { ...row, ignored: [] }), t("fix.radeonLighting.desc"));
  assert.equal(fixAbout("radeonLighting", undefined), t("fix.radeonLighting.desc"));
  assert.deepEqual(["unavailable", "auto", "on", "off"].map((state) => fixState({ ...row, state })), ["Unavailable", "Auto (on)", "Applied", "Not applied"]);
});

test("the number at the page's name is said with its words", () => {
  assert.deepEqual(fixCount(undefined), { count: 0, text: "0 fixes applied" });
  assert.deepEqual(fixCount({ rows: [], applied: 1 }), { count: 1, text: "1 fix applied" });
  assert.deepEqual(fixCount({ rows: [], applied: 3 }), { count: 3, text: "3 fixes applied" });
});

test("in the preview every fix can be applied and taken out again beside the player's own switches", () => {
  const facts = {};
  const world = {
    values: { ...defaults, Extra: "JAXE_MINE=1" },
    change: (changes) => (Object.assign(world.values, changes), preview.refresh(world)),
    fact: (name, value) => (facts[name] = value),
  };
  preview.refresh(world);
  assert.equal(facts.fixes.applied, 0);
  for (const { key } of schema.fixes.filter((fix) => fix.key !== "nvidiaMesh")) {
    const start = { ...world.values };
    preview.actions.apply({ key }, world);
    const row = facts.fixes.rows.find((own) => own.key === key);
    assert.deepEqual([row.state, row.act, row.reset, facts.fixes.applied], ["on", null, true, 1], key);
    preview.actions.reset({ key }, world);
    assert.deepEqual(world.values, start, key);
  }
});

test("NVIDIA's shader heap is said as a state with its number, and why nothing is offered when nothing is", async () => {
  assert.deepEqual(Object.values(heaps).map(heapState), ["Not set (512 MiB)", "Set to 2048 MiB", "Set to 512 MiB", "Set to 1024 MiB", "Unknown"]);
  const about = t("fixes.heapAbout", 2048);
  assert.ok(about.includes("512 MiB") && about.includes("2048 MiB"));
  assert.equal(heapAbout(heaps.notSet), about);
  assert.equal(heapAbout(heaps.set), about);
  assert.equal(heapAbout(heaps.foreign), `${about} ${t("fixes.heapForeign")}`);
  assert.equal(heapAbout(heaps.unknown), `${about} ${t("fixes.heapUnknownAbout")}`);
  await setLanguage("Deutsch");
  assert.deepEqual([heaps.notSet, heaps.set, heaps.unknown].map(heapState), ["Nicht gesetzt (512 MiB)", "Auf 2048 MiB gesetzt", "Unbekannt"]);
});

test("no text about the shader heap promises that it stops crashes", async () => {
  for (const language of ["English", "Deutsch"]) {
    await setLanguage(language);
    const keys = ["About", "AskSet", "SetWhat", "Effect", "Done", "Title"].map((name) => `fixes.heap${name}`);
    const texts = keys.map((key) => t(key, 2048)).join(" ");
    assert.doesNotMatch(texts, /prevent|stops? (these |the )?crash|fixes|verhindert|behebt/i, language);
  }
  await setLanguage("English");
  assert.match(t("fixes.heapEffect"), /has not been verified/);
});

test("in the preview the question about the shader heap says what changes, that Windows asks, and how to undo it", async () => {
  const facts = {};
  let asked;
  const stage = { step: () => {}, pause: async () => {}, ask: async (question) => ((asked = question), 0), cancel: () => { throw new Error("cancelled"); } };
  const world = { fact: (name, value) => (facts[name] = value), job: (_, work) => work(stage) };
  const done = await preview.actions.heap({ act: "set" }, world);
  assert.deepEqual(asked.lines.map(({ key }) => key), ["fixes.heapAskSet", "fixes.heapSetWhat", "fixes.heapAdmin", "fixes.heapUndo", "fixes.heapEffect"]);
  assert.deepEqual([done.key, facts.shaderHeap.state, facts.shaderHeap.acts], ["fixes.heapDone", "set", ["remove"]]);
  await preview.actions.heap({ act: "remove" }, world);
  assert.deepEqual(asked.lines.map(({ key }) => key), ["fixes.heapAskRemove", "fixes.heapRemoveWhat", "fixes.heapAdmin", "fixes.heapRedo"]);
  assert.equal(facts.shaderHeap.state, "notSet");
  // A No changes nothing.
  stage.ask = async () => 1;
  await assert.rejects(() => preview.actions.heap({ act: "set" }, world), /cancelled/);
  assert.equal(facts.shaderHeap.state, "notSet");
});
