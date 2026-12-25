// The slider itself.
import assert from "node:assert/strict";
import { test } from "node:test";
import "./dom.mjs";
import { rows } from "../src/state/schema.ts";

const { slider } = await import("../src/controls/slider.ts");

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
