// The everyday settings on the Play page: the same rows as on their pages, for the same values.
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { afterEach, test } from "node:test";
import "./dom.mjs";
import { rules as playRules } from "../src/areas/play/rules.ts";
import { helpParagraphs, setLanguage, t } from "../src/state/i18n.ts";
import { availability, isChanged, shown, visible } from "../src/state/rules.ts";
import { defaults, rows, schema } from "../src/state/schema.ts";

// The rows bring every area along, and one of them takes style sheets as text, which only Vite can load.
registerHooks({
  resolve: (name, context, next) => (name.endsWith(".css?inline") ? { url: "data:text/javascript,export default ''", shortCircuit: true } : next(name, context)),
});

const { EVERYDAY, everydayRows, everydaySection } = await import("../src/areas/play/everyday.ts");
const { settingRow } = await import("../src/pages/row.ts");

// The shared stand-in for elements forgets classes, and the reason of a row that is off only shows with one.
const createElement = document.createElement;
document.createElement = (tag) => {
  const element = createElement(tag);
  const classes = new Set();
  element.classList = { toggle: (name, on) => void (on ? classes.add(name) : classes.delete(name)), contains: (name) => classes.has(name), add: (name) => void classes.add(name), remove: (name) => void classes.delete(name) };
  return element;
};

// The rules of the Play page as they are, whatever a test puts in their place.
const own = { ...playRules };
afterEach(async () => {
  for (const name of ["visible", "availability"]) {
    if (name in own) playRules[name] = own[name];
    else delete playRules[name];
  }
  await setLanguage("English");
});

const newest = { old: false, lens: true, flare: true, starburst: true };
const pcs = {
  "an NVIDIA card": { values: {}, facts: { hardware: { gpu: "NVIDIA GeForce RTX 4070", generation: "Other", isAmd: false }, engine: newest } },
  "a Radeon RX 6000 with the older engine": {
    values: { Engine: "RX 6000 build", Upscaler: "Game", FrameRate: "60" },
    facts: { hardware: { gpu: "AMD Radeon RX 6700 XT", generation: "RDNA2", isAmd: true }, engine: { old: true, lens: false, flare: false, starburst: false } },
  },
  "a PC where a rule takes frame generation away": { values: { FrameGen: "FSR 2x" }, facts: { engine: newest }, without: ["FrameGen"] },
};

/** A window with the group and, as on their pages, a row for each of its settings. Every edit shows in both. */
function open({ values = {}, facts = {}, without = [], editable = true } = {}) {
  if (without.length) playRules.visible = ({ key }) => !without.includes(key);
  const state = { values: { ...defaults, ...values }, pages: [], edits: [] };
  const app = {
    settings: {
      get values() {
        return state.values;
      },
      editable,
    },
    facts: { known: facts },
    world: () => ({ values: state.values, facts }),
    edit: (changes) => {
      state.edits.push(changes);
      state.values = { ...state.values, ...changes };
      sync();
    },
    describe: () => {},
    toast: () => {},
    show: (page) => state.pages.push(page),
  };
  const group = everydaySection(app);
  const page = new Map(everydayRows().map(({ row }) => [row.key, settingRow(app, row)]));
  const sync = () => (group.sync(), page.forEach((view) => view.sync()));
  sync();
  const inGroup = (key) => group.element.all((element) => element.attributes["data-key"] === key)[0];
  return { app, state, group, inGroup, onPage: (key) => page.get(key).element };
}

const part = (row, name) => row.all((element) => element.className === name)[0];
const buttons = (row) => part(row, "row-control").all(({ tag }) => tag === "button");
const click = (element) => element.dispatchEvent(new Event("click"));

/** What a row tells the player: whether it is there, its name, the line under it, its value, and what can be picked. */
function read(row) {
  if (row.hidden) return { hidden: true };
  const control = part(row, "row-control");
  return {
    hidden: false,
    name: part(row, "row-name").text,
    changed: !part(row, "dot").hidden,
    line: part(row, "row-hint").text,
    value: control.all((element) => element.attributes["aria-checked"] === "true" || element.className === "combo-text").map((element) => element.text),
    choices: buttons(row).filter((button) => !button.hidden).map((button) => button.dataset.value ?? button.attributes.role),
    disabled: buttons(row).map((button) => button.disabled === true),
  };
}

test("the group has the settings of everyday use, each one a row of a settings page", () => {
  assert.deepEqual(EVERYDAY, ["Resolution", "Upscaler", "UpscaleQuality", "FrameRate", "FrameGen", "Overlay", "Intro"]);
  assert.deepEqual(everydayRows().map(({ row }) => row.key), EVERYDAY);
  assert.ok(everydayRows().every(({ page }) => page.settings));
});

for (const [name, pc] of Object.entries(pcs)) {
  test(`with ${name} the group shows exactly the rows their pages show, with the same name, value, choices and state`, () => {
    const { app, inGroup, onPage } = open(pc);
    for (const key of EVERYDAY) {
      const { row } = rows.get(key);
      assert.equal(inGroup(key).hidden, !visible(row, app.world()), key);
      assert.deepEqual(read(inGroup(key)), read(onPage(key)), key);
      if (inGroup(key).hidden) continue;
      assert.equal(read(inGroup(key)).name, t(`lbl.${key}`));
      assert.equal(read(inGroup(key)).changed, isChanged(row, app.world()), key);
      assert.equal(read(inGroup(key)).disabled.every(Boolean), !availability(row, app.world()).enabled, key);
    }
  });
}

test("a row that has no effect on this PC is absent from the group, and the group goes when all of them are", () => {
  const one = open(pcs["a PC where a rule takes frame generation away"]);
  assert.equal(one.inGroup("FrameGen").hidden, true);
  assert.equal(one.inGroup("FrameRate").hidden, false);
  assert.equal(one.group.element.hidden, false);
  const none = open({ without: EVERYDAY });
  assert.equal(none.group.element.hidden, true);
});

test("a pick in the group is saved as on its page and shows on the page, and the other way round", () => {
  const { state, inGroup, onPage } = open({ values: { Upscaler: "FSR", FrameGen: "FSR 2x", AmdNrFgMode: "FSR-FG 2x", Overlay: "Off", Intro: "Skip" } });
  const pick = (row, choice) => click(buttons(row).find((button) => button.dataset.value === choice));

  pick(inGroup("Upscaler"), "XeSS");
  assert.equal(state.values.Upscaler, "XeSS");
  assert.deepEqual(read(onPage("Upscaler")).value, ["XeSS"]);

  click(buttons(inGroup("Overlay"))[0]);
  assert.equal(state.values.Overlay, "On");
  assert.deepEqual(read(onPage("Overlay")).value, ["On"]);
  assert.equal(read(onPage("Overlay")).changed, defaults.Overlay !== "On");

  // A closed list takes the next choice with the arrow key, and the row that goes with it moves along.
  buttons(inGroup("FrameGen"))[0].dispatchEvent(Object.assign(new Event("keydown", { cancelable: true }), { key: "ArrowDown" }));
  assert.deepEqual(state.edits.at(-1), { FrameGen: "XeSS 2x", AmdNrFgMode: "Off" });
  assert.deepEqual(read(onPage("FrameGen")).value, ["XeSS 2x"]);

  pick(onPage("Intro"), "Play");
  assert.deepEqual(read(inGroup("Intro")).value, ["Play"]);
  assert.equal(read(inGroup("Intro")).changed, true);
});

test("a setting changed from outside shows in the group at the next look", () => {
  const { app, state, group, inGroup } = open({ values: { FrameRate: "60" } });
  state.values = { ...state.values, FrameRate: "120", Ultrawide: schema.ultrawide.at(-1) };
  group.sync();
  assert.deepEqual(read(inGroup("FrameRate")).value, ["120"]);
  assert.deepEqual(read(inGroup("Resolution")).value, [schema.ultrawide.at(-1)]);
  assert.equal(shown(rows.get("Resolution").row, app.world()), schema.ultrawide.at(-1));
});

test("Upscale quality is off without an upscaler of jaxe and says why, in the group and on its page", () => {
  for (const upscaler of ["Off", "Game"]) {
    const { inGroup, onPage } = open({ values: { Upscaler: upscaler } });
    for (const row of [inGroup("UpscaleQuality"), onPage("UpscaleQuality")]) {
      assert.deepEqual(read(row).disabled, [true], upscaler);
      assert.equal(read(row).line, t("app.noUpscaler"));
      // Only a line with this class shows in the group.
      assert.deepEqual([part(row, "row-hint").hidden, part(row, "row-hint").classList.contains("whole")], [false, true]);
    }
  }
  const { inGroup } = open({ values: { Upscaler: "FSR" } });
  assert.deepEqual(read(inGroup("UpscaleQuality")).disabled, [false]);
  assert.notEqual(read(inGroup("UpscaleQuality")).line, t("app.noUpscaler"));
  assert.equal(part(inGroup("UpscaleQuality"), "row-hint").classList.contains("whole"), false);
});

test("a row that a rule turns off gives the rule's reason in the group", () => {
  playRules.availability = ({ key }) => (key === "FrameGen" ? { enabled: false, why: "probe.newest" } : undefined);
  const { inGroup } = open();
  assert.deepEqual(read(inGroup("FrameGen")).disabled, [true]);
  assert.equal(read(inGroup("FrameGen")).line, t("probe.newest"));
});

test("while settings cannot be changed, every control of the group is off", () => {
  const { inGroup } = open({ editable: false });
  for (const key of EVERYDAY) assert.ok(read(inGroup(key)).disabled.every(Boolean), key);
});

test("every row of the group unfolds its help with a button, for the page has no help panel", async () => {
  for (const language of ["English", "Deutsch (German)"]) {
    await setLanguage(language);
    const { inGroup } = open();
    for (const key of EVERYDAY) {
      const row = inGroup(key);
      const [more] = row.all((element) => element.tag === "button" && "aria-controls" in element.attributes);
      const help = part(row, "row-help");
      assert.equal(more.attributes["aria-label"], t("app.help"));
      // Seven buttons with one name: each is described by the name of its setting.
      assert.equal(row.all((element) => element.attributes.id === more.attributes["aria-describedby"])[0].text, t(`lbl.${key}`));
      assert.deepEqual([more.attributes["aria-expanded"], help.hidden], ["false", true]);
      click(more);
      assert.deepEqual([more.attributes["aria-expanded"], help.hidden], ["true", false]);
      assert.ok(helpParagraphs(key).length > 0, key);
      for (const paragraph of helpParagraphs(key)) assert.ok(help.text.includes(paragraph), key);
      click(more);
      assert.equal(help.hidden, true);
    }
  }
});

test("the group leads to the pages of its settings", () => {
  const { state, group } = open();
  const links = group.element.all((element) => element.className === "play-everyday-pages")[0].all(({ tag }) => tag === "button");
  assert.deepEqual(links.map((link) => link.text), ["Graphics", "Frame generation", "System"].map((key) => t(`nav.${key}`)));
  links.forEach(click);
  assert.deepEqual(state.pages, ["Graphics", "Frame generation", "System"]);
  for (const link of links) assert.equal(link.attributes["aria-description"], t("play.everydayPage", link.text));
});

test("the Play page has the group, with a row for each of its settings, after the profiles", async () => {
  const { area } = await import("../src/areas/play/index.ts");
  const { app } = open();
  const page = area.pages.Play({ ...app, jobs: { subscribe: () => () => {}, running: undefined }, run: async () => undefined, job: async () => false, preview: true });
  const [group] = page.element.all((element) => element.className === "section play-everyday");
  assert.ok(group);
  assert.deepEqual(group.all((element) => element.className === "row").map((row) => row.attributes["data-key"]), EVERYDAY);
  const parts = page.element.children.map((child) => child.all((element) => /play-profiles|play-everyday$|play-columns/.test(element.className))[0]?.className);
  assert.deepEqual(parts, ["play-columns", "play-profiles", "section play-everyday", "play-columns"]);
});
