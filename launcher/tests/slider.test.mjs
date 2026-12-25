// The slider itself, with what h() and the slider need of a document.
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { after, before, test } from "node:test";
import { rows } from "../src/state/schema.ts";

// Only Vite can load the icons.
registerHooks({
  resolve: (name, context, next) => (name.endsWith("/icons/index.ts") ? { url: "data:text/javascript,export const icon = () => null", shortCircuit: true } : next(name, context)),
});

class Element extends EventTarget {
  children = [];
  dataset = {};
  style = { setProperty: () => {} };
  classList = { toggle: () => {} };
  constructor(tag) {
    super();
    this.tag = tag;
  }
  append(...children) {
    this.children.push(...children);
  }
  setAttribute() {}
  removeAttribute() {}
  toggleAttribute() {}
}

let slider;
before(async () => {
  globalThis.document = { createElement: (tag) => new Element(tag) };
  ({ slider } = await import("../src/controls/slider.ts"));
});
after(() => delete globalThis.document);

/** Sharpening on the profile, with what was picked and a way to press a mouse button on the track. */
function sharpening() {
  const picks = [];
  const { choices } = rows.get("D_upscaler_sharpening").row;
  const control = slider({ key: "D_upscaler_sharpening", choices, labelledBy: "", describedBy: "", pick: (choice) => picks.push(choice) });
  control.show("Profile", choices);
  const input = control.element.children.find(({ tag }) => tag === "input");
  return { control, picks, press: (button) => input.dispatchEvent(Object.assign(new Event("pointerdown"), { button })) };
}

test("only the left mouse button takes a slider off the profile", () => {
  const { picks, press } = sharpening();
  press(2);
  press(1);
  assert.deepEqual(picks, []);
  press(0);
  assert.deepEqual(picks, ["off"]);
});

test("a slider that is off stays on the profile", () => {
  const { control, picks, press } = sharpening();
  control.enable(false);
  press(0);
  assert.deepEqual(picks, []);
});
