import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { Element } from "./dom.mjs";
import cases from "./theme-edges.json" with { type: "json" };

// Only Vite can load a style sheet as a text.
registerHooks({
  resolve: (name, context, next) => (name.endsWith(".css?inline") ? { url: "data:text/javascript,export default ''", shortCircuit: true } : next(name, context)),
});

// What a shelter needs of a document beyond dom.mjs.
globalThis.CSSStyleSheet = class {
  cssRules = [];
  replaceSync(css) {
    this.css = css;
  }
};
Object.assign(Element.prototype, {
  attachShadow() {
    this.shadowRoot = new Element("#shadow");
    this.shadowRoot.activeElement = null;
    return this.shadowRoot;
  },
  showPopover() {
    this.isShown = "popover";
  },
  hidePopover() {
    this.isShown = undefined;
  },
  showModal() {
    this.isShown = "modal";
    this.open = true;
  },
  close() {
    this.isShown = undefined;
    this.open = false;
  },
  focus() {},
  contains(other) {
    return this.all((one) => one === other).length > 0;
  },
  /** Every point is on the button with this text. */
  elementFromPoint() {
    return this.all((one) => one.tag === "button" && one.text === clicked)[0] ?? null;
  },
  remove() {
    this.isGone = true;
  },
});
/** What stands where the player clicked last. */
let clicked = "";
const styleOf = (element) => {
  const values = new Map();
  element.style = { setProperty: (name, value) => values.set(name, value), removeProperty: (name) => values.delete(name), get: (name) => values.get(name) };
  return element;
};
document.documentElement = styleOf(new Element("html"));
document.adoptedStyleSheets = [];
document.activeElement = null;
document.getAnimations = () => [];
/** Whether a dialog of the page is open. */
let isUnderDialog = false;
document.querySelector = (selector) => (selector === "dialog:modal" && isUnderDialog ? {} : null);
globalThis.HTMLElement = Element;
globalThis.requestAnimationFrame = (run) => setTimeout(run, 16);
globalThis.cancelAnimationFrame = (id) => clearTimeout(id);

const { cssValue, groups, tokens } = await import("../src/theme/tokens.ts");
const { startOf } = await import("../src/theme/theme.ts");
const { contrast, hardToRead, parse, toHex } = await import("../src/areas/themes/colors.ts");
const { Draft, isSame, parts, withValue } = await import("../src/areas/themes/draft.ts");
const { choose, preview: show, resetLook, startLook, whenStopped } = await import("../src/areas/themes/look.ts");
const { freeName } = await import("../src/areas/themes/editor.ts");
const { startTrials } = await import("../src/areas/themes/trial.ts");
const { preview } = await import("../src/areas/themes/preview.ts");
const { FactStore } = await import("../src/state/facts.ts");
const { openDialog } = await import("../src/controls/dialog.ts");
const { startKeyboard } = await import("../src/shell/keyboard.ts");
const { t } = await import("../src/state/i18n.ts");

const accent = () => document.documentElement.style.get("--accent");
const plain = { name: "Plain", base: "Midnight", colors: { accent: "#123456" } };
const risky = { ...plain, name: "Risky", css: "body { display: none }" };
const facts = (theme, more = {}) => ({ list: [], active: null, trial: null, theme, ...more });

test("the editor takes and refuses the values the backend takes and refuses", () => {
  for (const type of ["color", "font", "gradient", "image"]) {
    const token = tokens.find((one) => one.type === type);
    for (const value of cases[type].fits) assert.notEqual(cssValue(token, value), undefined, `${type}: ${value}`);
    for (const value of cases[type].wrong) assert.equal(cssValue(token, value), undefined, `${type}: ${value}`);
  }
});

test("the editor has every token of the catalogue once", () => {
  assert.equal(new Set(parts).size, parts.length);
  assert.equal(parts.length, 4 + tokens.length);
});

test("the sample themes of the preview have only what the catalogue allows", () => {
  const { read, use } = preview.actions;
  assert.equal(typeof use, "function");
  assert.equal(preview.facts.themes.list.length, 2);
  for (const { id } of preview.facts.themes.list) {
    const { theme } = read({ id });
    for (const [group, values] of Object.entries(theme)) {
      if (typeof values !== "object") continue;
      for (const [name, value] of Object.entries(values)) {
        const token = groups.find((one) => one.id === group)?.tokens.find((one) => one.id === name);
        assert.notEqual(token && cssValue(token, value), undefined, `${id}: ${group}.${name}`);
      }
    }
  }
});

test("undo takes back one change at a time, and one drag of a slider is one change", () => {
  const draft = new Draft(plain);
  for (let i = 1; i <= 30; i++) draft.set("shape.cardRadius", i, 1000 + i * 16);
  draft.set("colors.bg", "#000000", 1500);
  draft.set("shape.cardRadius", 5, 1510);
  draft.set("shape.cardRadius", 6, 9000);
  assert.equal(draft.now.shape.cardRadius, 6);
  const seen = [];
  while (draft.canUndo) {
    draft.undo();
    seen.push([draft.now.shape?.cardRadius, draft.now.colors.bg]);
  }
  assert.deepEqual(seen, [[5, "#000000"], [30, "#000000"], [30, undefined], [undefined, undefined]]);
  assert.equal(draft.isChanged, false);
  assert.equal(draft.now.shape, undefined);
  draft.redo();
  draft.redo();
  assert.deepEqual([draft.now.shape.cardRadius, draft.now.colors.bg], [30, "#000000"]);
  // A change after going back ends the way forward.
  draft.set("name", "Other", 20_000);
  assert.equal(draft.canRedo, false);
});

test("discard goes back to what was saved last, and can be undone", () => {
  const draft = new Draft(plain);
  draft.set("css", ".a {}", 1000);
  const saving = draft.now;
  // Typed while the save was on its way.
  draft.set("css", ".a { color: red }", 1100);
  draft.keep(saving);
  assert.equal(draft.isChanged, true);
  draft.discard();
  assert.equal(draft.now.css, ".a {}");
  assert.equal(draft.isChanged, false);
  draft.undo();
  assert.equal(draft.now.css, ".a { color: red }");
});

test("a value that is taken back leaves nothing behind, and the theme before is not touched", () => {
  const without = withValue(plain, "colors.accent", undefined);
  assert.deepEqual(without, { name: "Plain", base: "Midnight" });
  assert.equal(plain.colors.accent, "#123456");
  assert.ok(isSame(plain, withValue(without, "colors.accent", "#123456")));
  assert.ok(!isSame(plain, without));
});

test("colours are read as typed and as the browser writes them", () => {
  assert.equal(toHex("#2df"), "#22ddff");
  assert.equal(toHex("rgb(40, 215, 254)"), "#28d7fe");
  assert.equal(toHex("rgba(0, 0, 0, 0.5)"), "#00000080");
  assert.equal(toHex("color(srgb 1 0.5 0 / 0.25)"), "#ff800040");
  assert.equal(toHex("rgba(0, 0, 0, 0)"), "#00000000");
  for (const other of ["", "red", "color(display-p3 1 0 0)", "#12345"]) assert.equal(parse(other), undefined, other);
});

test("a text under 4.5 to 1 on its background is pointed out, but only where the theme set one of the two", () => {
  assert.equal(contrast("#000000", "#ffffff").toFixed(1), "21.0");
  assert.equal(contrast("#777777", "#ffffff").toFixed(2), "4.48");
  // Half see-through white on black is a grey.
  assert.ok(contrast("#ffffff80", "#000000") < 6);
  assert.deepEqual(hardToRead({ name: "a", base: "Red" }), []);
  const dark = hardToRead({ name: "a", base: "Red", colors: { text: "#333333" } });
  assert.deepEqual(dark.map(({ text, back }) => [text, back]), [["text", "bg"], ["text", "surface"], ["text", "surface2"]]);
  assert.deepEqual(hardToRead({ name: "a", base: "Red", colors: { text: "#ffffff" } }), []);
});

test("the window shows the editor's theme, else the trial's, else the one that is on, else the built-in one", () => {
  const trial = { id: "Risky", number: 3, seconds: 15 };
  assert.deepEqual(choose("Red", undefined), ["Red"]);
  assert.deepEqual(choose("Midnight", facts(plain, { active: "Plain" })), ["Midnight", plain]);
  assert.deepEqual(choose("midnight", facts(plain, { active: "Plain" })), ["Midnight", plain]);
  // `Theme` was changed by a click, by hand or by the old launcher.
  assert.deepEqual(choose("Gold", facts(plain, { active: "Plain" })), ["Gold"]);
  assert.deepEqual(choose("Gold", facts(risky, { trial })), ["Midnight", risky]);
  assert.deepEqual(choose("Gold", facts(risky, { trial }), undefined, 3), ["Gold"]);
  assert.deepEqual(choose("Gold", facts(risky, { trial }), { ...plain, base: "Slate" })[0], "Slate");
});

test("a new theme has a name of its own", () => {
  assert.equal(freeName("My theme", []), "My theme");
  assert.equal(freeName("My theme", ["my THEME", "My theme 2", "Other"]), "My theme 3");
});

/** An App with what the trial and the look need of it. */
function appWith(answers = {}) {
  const calls = [];
  return {
    calls,
    toasts: [],
    facts: new FactStore({}),
    settings: { values: { Theme: "Red" } },
    toast(text) {
      this.toasts.push(text);
    },
    async run(name, input) {
      calls.push([name, input]);
      return name in answers ? answers[name] : null;
    },
  };
}

/** The backend never gives a number twice either. */
let trials = 0;

function openTrial(context, app, theme = risky) {
  let now = 0;
  const trial = { id: "Risky", number: ++trials, seconds: 15 };
  context.mock.timers.enable({ apis: ["setInterval", "setTimeout"] });
  context.mock.method(performance, "now", () => now);
  const stop = new AbortController();
  startLook(app.facts, () => "Red");
  startTrials(app, stop.signal);
  app.facts.receive("themes", facts(theme, { trial }));
  context.mock.timers.tick(100);
  const host = () => document.documentElement.children.at(-1);
  const buttons = () => host().shadowRoot.all((one) => one.tag === "button");
  return {
    stop,
    host: host(),
    now: host,
    trial,
    buttons: () => buttons().map((one) => one.text),
    click: async (text, detail = 1) => {
      buttons().find((one) => one.text.includes(text)).dispatchEvent(Object.assign(new Event("click"), { detail }));
      await Promise.resolve();
    },
    pass: (milliseconds) => {
      for (let i = 0; i < milliseconds; i += 200) {
        now += 200;
        context.mock.timers.tick(200);
      }
    },
  };
}

test("without an answer in 15 seconds the look before is back, whatever the backend says", (context) => {
  const app = appWith();
  const { host, pass, stop, trial } = openTrial(context, app);
  assert.equal(accent(), "#123456");
  assert.ok(host.shadowRoot.text.includes(t("themes.goBack")));
  pass(14_800);
  assert.deepEqual([accent(), host.isGone], ["#123456", undefined]);
  pass(400);
  assert.notEqual(accent(), "#123456");
  assert.equal(host.isGone, true);
  assert.deepEqual(app.calls, [["themes.back", { number: trial.number }]]);
  // The backend has not heard of it yet: another fact does not bring it back.
  app.facts.receive("themes", facts(risky, { trial: { ...trial } }));
  pass(400);
  assert.notEqual(accent(), "#123456");
  assert.equal(app.calls.length, 1);
  stop.abort();
});

const cssOnPage = () => [...new Set(document.adoptedStyleSheets.map((sheet) => sheet.css))].join("");

test("a theme with css is only kept by an answer that no css of a theme can disguise", async (context) => {
  const app = appWith();
  const { host, now, buttons, click, pass, stop, trial } = openTrial(context, app);
  assert.equal(cssOnPage(), risky.css);
  assert.deepEqual(buttons(), [t("themes.goBack"), t("themes.keep")]);
  pass(10_000);
  await click(t("themes.keep"));
  // Nothing is kept yet. The css is gone, and the player has the whole time again.
  assert.deepEqual([host.isGone, now().isGone, cssOnPage(), accent()], [true, undefined, "", "#123456"]);
  assert.ok(now().shadowRoot.text.includes(t("themes.keepSure")));
  assert.deepEqual(app.calls, []);
  // A click in the same place would go back.
  assert.deepEqual(buttons(), [t("themes.keep"), t("themes.goBack")]);
  pass(10_000);
  await click(t("themes.keep"));
  assert.equal(now().isGone, true);
  assert.deepEqual(app.calls, [["themes.keep", { number: trial.number }]]);
  assert.equal(cssOnPage(), risky.css);
  pass(20_000);
  assert.equal(accent(), "#123456");
  assert.equal(app.calls.length, 1);
  stop.abort();
});

test("css that moves the first question cannot bring both answers that keep a theme to one place", async (context) => {
  const app = appWith();
  const { buttons, click, pass, stop } = openTrial(context, app);
  pass(1000);
  clicked = t("themes.keep");
  await click(t("themes.keep"));
  assert.deepEqual(buttons(), [t("themes.goBack"), t("themes.keep")]);
  clicked = "";
  pass(15_200);
  stop.abort();
});

test("the second question goes back like the first, and leaves no theme without its css behind", async (context) => {
  const app = appWith();
  const { now, click, pass, stop, trial } = openTrial(context, app);
  pass(1000);
  await click(t("themes.keep"));
  pass(15_200);
  assert.equal(now().isGone, true);
  assert.notEqual(accent(), "#123456");
  assert.deepEqual(app.calls, [["themes.back", { number: trial.number }]]);
  show(risky);
  pass(200);
  assert.equal(cssOnPage(), risky.css);
  show(undefined);
  pass(200);
  stop.abort();
});

test("a theme without css is kept with one answer, and later not asked about again", async (context) => {
  const app = appWith();
  const { now, click, pass, stop, trial } = openTrial(context, app, { ...plain, name: "Risky", layout: { sidebar: "right" } });
  pass(1000);
  await click(t("themes.keep"));
  assert.equal(now().isGone, true);
  assert.deepEqual(app.calls, [["themes.keep", { number: trial.number }]]);
  pass(20_000);
  assert.equal(app.calls.length, 1);
  stop.abort();
});

test("the question stays above dialogs, whichever came first", async (context) => {
  const app = appWith();
  document.body = new Element("body");
  const dialog = () => document.body.children.at(-1);
  const open = () => {
    isUnderDialog = true;
    void openDialog({ title: "x", width: 1, body: new Element("p"), buttons: [] });
  };
  open();
  const { now, stop } = openTrial(context, app);
  const top = () => now().shadowRoot.children[0].isShown;
  assert.equal(top(), "modal");
  isUnderDialog = false;
  dialog().dispatchEvent(new Event("close"));
  assert.equal(top(), "popover");
  open();
  assert.equal(top(), "modal");
  // Esc, as the browser tells a dialog.
  now().shadowRoot.dispatchEvent(new Event("cancel"));
  assert.equal(now().isGone, true);
  assert.deepEqual(app.calls.map(([name]) => name), ["themes.back"]);
  isUnderDialog = false;
  stop.abort();
});

test("a trial the backend ended closes the question and the preview of the editor", (context) => {
  const app = appWith();
  const { host, pass, stop } = openTrial(context, app);
  let stopped = 0;
  whenStopped(() => stopped++);
  show({ ...risky, colors: { accent: "#abcdef" } });
  pass(200);
  assert.equal(accent(), "#abcdef");
  app.facts.receive("themes", facts(null));
  assert.equal(host.isGone, true);
  assert.equal(stopped, 1);
  assert.notEqual(accent(), "#abcdef");
  assert.deepEqual(app.calls, []);
  stop.abort();
});

test("Ctrl+Shift+F8 turns the own theme off at once, also when the backend refuses", async (context) => {
  context.mock.timers.enable({ apis: ["setTimeout"] });
  const page = new EventTarget();
  const added = globalThis.addEventListener;
  globalThis.addEventListener = page.addEventListener.bind(page);
  const stop = new AbortController();
  const app = appWith({ "themes.reset": undefined });
  try {
    startLook(app.facts, () => "Midnight");
    app.facts.receive("themes", facts({ ...plain, base: "Midnight" }, { active: "Plain" }));
    context.mock.timers.tick(100);
    assert.equal(accent(), "#123456");
    startKeyboard({ plainTheme: () => void resetLook(app) }, stop.signal);
    const press = (more) => page.dispatchEvent(Object.assign(new Event("keydown", { cancelable: true }), { key: "F8", ctrlKey: true, shiftKey: false, ...more }));
    press({});
    assert.equal(accent(), "#123456");
    assert.equal(press({ shiftKey: true }), false);
    assert.notEqual(accent(), "#123456");
    await Promise.resolve();
    context.mock.timers.tick(100);
    assert.notEqual(accent(), "#123456");
    assert.deepEqual(app.calls, [["themes.reset", undefined]]);
  } finally {
    stop.abort();
    globalThis.addEventListener = added;
  }
});

test("the number keys open the pages on every keyboard, but not the keypad's other functions", () => {
  const stop = new AbortController();
  const page = new EventTarget();
  const [added, shown] = [globalThis.addEventListener, globalThis.document];
  globalThis.addEventListener = () => {};
  globalThis.document = { addEventListener: page.addEventListener.bind(page), querySelector: () => null };
  globalThis.HTMLInputElement = globalThis.HTMLTextAreaElement = class {};
  const opened = [];
  try {
    startKeyboard({ show: (key) => opened.push(key) }, stop.signal);
    const press = (key, code, more) => page.dispatchEvent(Object.assign(new Event("keydown", { cancelable: true }), { key, code, ctrlKey: false, shiftKey: false, ...more }));
    press("3", "Digit3");
    press('"', "Digit3");
    press("3", "Numpad3");
    assert.deepEqual(opened, ["Detail", "Detail", "Detail"]);
    press("PageDown", "Numpad3");
    press("3", "Digit3", { shiftKey: true });
    press("9", "Digit9");
    press("a", "KeyA");
    assert.equal(opened.length, 3);
  } finally {
    stop.abort();
    globalThis.addEventListener = added;
    globalThis.document = shown;
    delete globalThis.HTMLInputElement;
    delete globalThis.HTMLTextAreaElement;
  }
});

test("the editor shows what a theme's look brings, and the colours it has set itself", () => {
  const theme = { name: "Mine", base: "Red", shape: { look: "redline" } };
  assert.deepEqual([startOf(theme).get("cardRadius"), startOf(theme).get("solid"), startOf({ ...theme, shape: {} }).get("cardRadius")], [3, "#cf333a", undefined]);
  assert.deepEqual(hardToRead({ ...theme, colors: { solid: "#ffe0e0" } }).map(({ text, back }) => [text, back]), [["solidText", "solid"]]);
  assert.deepEqual(hardToRead({ ...theme, colors: { solid: "#8a1016" } }), []);
});

test("picking a look in the preview goes back to the built-in themes", () => {
  const told = [];
  const world = { values: { Theme: "Red" }, change: () => {}, fact: (name, value) => told.push([name, value.look, value.active]) };
  preview.actions.use({ id: "Paper Lantern" }, world);
  preview.actions.look({ look: "legacy" }, world);
  preview.actions.look({ look: "redline" }, world);
  assert.deepEqual(told, [["themes", "redline", "Paper Lantern"], ["themes", "legacy", null], ["themes", "redline", null]]);
});
