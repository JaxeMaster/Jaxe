// The box for Advanced switches.
import assert from "node:assert/strict";
import { test } from "node:test";
import "./dom.mjs";

const { switchesBox } = await import("../src/controls/switches.ts");
const { savedSwitches } = await import("../src/state/values.ts");
const { Settings } = await import("../src/state/settings.ts");

/** The box with a saved value, a way to type into it, and what it asked to save. */
function box(saved) {
  const picks = [];
  const control = switchesBox({ key: "Extra", choices: [], labelledBy: "", describedBy: "", pick: (value) => picks.push(value) }, () => {});
  const [input] = control.element.all(({ tag }) => tag === "input");
  control.show(saved, []);
  const type = (value) => {
    input.value = value;
    input.dispatchEvent(new Event("input"));
  };
  return { control, input, picks, type, press: (key) => input.dispatchEvent(Object.assign(new Event("keydown"), { key })) };
}

test("plain switches are saved as they are typed", () => {
  const { picks, type } = box("");
  type("JAXE_VSYNC=0");
  type("JAXE_VSYNC=1 ");
  assert.deepEqual(picks, ["JAXE_VSYNC=0", "JAXE_VSYNC=1"]);
});

test("an empty value waits for confirmation and clearing the box still saves", () => {
  const { picks, type, press } = box("JAXE_VSYNC=1");
  type("JAXE_VSYNC=");
  assert.deepEqual(picks, []);
  press("F5");
  type("");
  assert.deepEqual(picks, ["JAXE_VSYNC=", ""]);
});

test("a switch that names a file is saved once it is complete, not at every letter", () => {
  for (const [end, name] of [["Enter", "keydown"], ["F5", "keydown"], [undefined, "blur"]]) {
    const { control, input, picks, type } = box("JAXE_VSYNC=1");
    type("JAXE_VSYNC=1;JAXE_LOG=D:");
    type("JAXE_VSYNC=1;JAXE_LOG=D:\\log");
    // The page is drawn again meanwhile, as at any news from the backend.
    control.show("JAXE_VSYNC=1", []);
    assert.deepEqual([picks, input.value], [[], "JAXE_VSYNC=1;JAXE_LOG=D:\\log"]);
    input.dispatchEvent(Object.assign(new Event(name), { key: end }));
    input.dispatchEvent(new Event("blur"));
    assert.deepEqual(picks, ["JAXE_VSYNC=1;JAXE_LOG=D:\\log"]);
    // Not allowed: the box shows what is saved.
    control.show("JAXE_VSYNC=1", []);
    assert.equal(input.value, "JAXE_VSYNC=1");
  }
});

test("a file that is saved already does not hold back other changes", () => {
  const { picks, type } = box("JAXE_LOG=D:\\log");
  type("JAXE_LOG=D:\\log;JAXE_VSYNC=1");
  assert.deepEqual(picks, ["JAXE_LOG=D:\\log;JAXE_VSYNC=1"]);
});

/** `user_switches` and the trim of `accept_switches` in schema.rs, once. */
const rust = (value) => value.split(";").filter((entry) => entry && !/^\s*JAXE_INPUT_SCRIPT=/i.test(entry)).join(";").trim();

/** The box on settings whose saves clean the value as schema.rs does, each a pause after the edit. */
function typing(context, saved = "", allow = () => true) {
  context.mock.timers.enable({ apis: ["setTimeout"] });
  const file = { Extra: saved };
  let serial = 1;
  const settings = new Settings({ serial, state: "ready", values: { ...file } }, async ({ Extra }) => {
    if (!allow(Extra)) throw "refused";
    // accept_switches for the file, then Settings::read for the snapshot: schema.rs and settings.rs.
    file.Extra = rust(rust(Extra));
    return { serial: ++serial, state: "ready", values: { ...file } };
  });
  const control = switchesBox({ key: "Extra", choices: [], labelledBy: "", describedBy: "", pick: (Extra) => settings.edit({ Extra }) }, () => {});
  const [input] = control.element.all(({ tag }) => tag === "input");
  const show = () => control.show(settings.values.Extra, []);
  settings.subscribe(show);
  show();
  return {
    input,
    file,
    flush: () => settings.flush(),
    /** Types at the end of the box, then pauses until the save is done. */
    async type(text) {
      for (const letter of text) {
        input.value += letter;
        input.dispatchEvent(new Event("input"));
      }
      context.mock.timers.tick(1000);
      await settings.flush();
    },
  };
}

test("refusing a drive path typed one letter at a time leaves the previous switches intact", async (context) => {
  const saved = "JAXE_VSYNC=1";
  const writes = [];
  const { input, file, type, flush } = typing(context, saved, (value) => {
    writes.push(value);
    return !value.includes(":");
  });
  const entry = ";JAXE_LOG=Q:example.log";
  for (const letter of entry) await type(letter);
  assert.deepEqual([writes, file.Extra, input.value], [[], saved, saved + entry]);
  input.dispatchEvent(Object.assign(new Event("keydown"), { key: "Enter" }));
  await flush();
  assert.deepEqual([writes, file.Extra, input.value], [[saved + entry], saved, saved]);
});

test("a single letter can be committed and a longer word still saves automatically", async (context) => {
  const { input, file, type, flush } = typing(context);
  await type("JAXE_LOG=d");
  assert.equal(file.Extra, "");
  input.dispatchEvent(new Event("blur"));
  await flush();
  assert.equal(file.Extra, "JAXE_LOG=d");
  await type("ebug");
  assert.equal(file.Extra, "JAXE_LOG=debug");
});

test("a pause after the ; does not take it away: the next switch stays a switch of its own", async (context) => {
  const { input, file, type } = typing(context);
  await type("JAXE_VSYNC=1;");
  assert.deepEqual([input.value, file.Extra], ["JAXE_VSYNC=1;", "JAXE_VSYNC=1"]);
  await type("JAXE_HDR=1");
  assert.deepEqual([input.value, file.Extra], ["JAXE_VSYNC=1;JAXE_HDR=1", "JAXE_VSYNC=1;JAXE_HDR=1"]);
});

test("a space after the ; does not take it away either", async (context) => {
  const { input, file, type } = typing(context);
  await type("JAXE_VSYNC=1; ");
  assert.deepEqual([input.value, file.Extra], ["JAXE_VSYNC=1; ", "JAXE_VSYNC=1"]);
  await type("JAXE_HDR=1");
  assert.deepEqual([input.value, file.Extra], ["JAXE_VSYNC=1; JAXE_HDR=1", "JAXE_VSYNC=1; JAXE_HDR=1"]);
});

test("an empty entry at the start stays while the box is typed in", async (context) => {
  const { input, file, type } = typing(context);
  await type(" ;JAXE_A=1");
  await type(";");
  assert.deepEqual([input.value, file.Extra], [" ;JAXE_A=1;", "JAXE_A=1"]);
});

test("the window losing the focus leaves the box as it is, so the player can type on", async (context) => {
  const { input, file, type } = typing(context);
  await type("JAXE_VSYNC=1;");
  document.activeElement = input;
  input.dispatchEvent(new Event("blur"));
  delete document.activeElement;
  await type("JAXE_HDR=1");
  assert.deepEqual([input.value, file.Extra], ["JAXE_VSYNC=1;JAXE_HDR=1", "JAXE_VSYNC=1;JAXE_HDR=1"]);
});

test("what a save leaves out stays in the box while it is typed in, and goes when the box is left", async (context) => {
  const { input, file, type } = typing(context, "JAXE_A=1");
  await type(" ;;");
  assert.deepEqual([input.value, file.Extra], ["JAXE_A=1 ;;", "JAXE_A=1"]);
  await type("JAXE_B=2 ");
  assert.deepEqual([input.value, file.Extra], ["JAXE_A=1 ;;JAXE_B=2 ", "JAXE_A=1 ;JAXE_B=2"]);
  input.dispatchEvent(new Event("blur"));
  assert.equal(input.value, "JAXE_A=1 ;JAXE_B=2");
});

test("switches typed without a pause are saved as typed", async (context) => {
  const { input, file, type } = typing(context);
  await type("JAXE_VSYNC=1;JAXE_HDR=1");
  assert.deepEqual([input.value, file.Extra], ["JAXE_VSYNC=1;JAXE_HDR=1", "JAXE_VSYNC=1;JAXE_HDR=1"]);
});

test("another value than the typed one replaces it", () => {
  const { control, input, type } = box("JAXE_VSYNC=1");
  type("JAXE_VSYNC=1;");
  control.show("JAXE_VSYNC=0", []);
  assert.equal(input.value, "JAXE_VSYNC=0");
});

test("switches are cleaned as accept_switches in schema.rs does", () => {
  assert.equal(savedSwitches(" JAXE_A=1;;jaxe_input_script=a;JAXE_B=2 "), "JAXE_A=1;JAXE_B=2");
  assert.equal(savedSwitches("JAXE_A=1; ;  JAXE_INPUT_SCRIPT=;x"), "JAXE_A=1; ;x");
  assert.equal(savedSwitches(";"), "");
  for (const typed of ["JAXE_A=1; ", " ;JAXE_A=1", "JAXE_A=1 ; ;", " ; ; "]) assert.equal(savedSwitches(typed), rust(rust(typed)), typed);
  for (const typed of ["JAXE_A=1; ", " ;JAXE_A=1; ;", "a; ;b ; "]) assert.equal(savedSwitches(savedSwitches(typed)), savedSwitches(typed), typed);
});
