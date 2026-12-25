// The box for Advanced switches.
import assert from "node:assert/strict";
import { test } from "node:test";
import "./dom.mjs";

const { switchesBox } = await import("../src/controls/switches.ts");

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
  type("JAXE_VSYNC=");
  type("JAXE_VSYNC=1 ");
  assert.deepEqual(picks, ["JAXE_VSYNC=", "JAXE_VSYNC=1"]);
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
