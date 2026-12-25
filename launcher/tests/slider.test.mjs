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

test("a slider on the profile stands at the profile's value, and starts from there", () => {
  const { control, picks, press } = sharpening();
  const { choices } = rows.get("D_upscaler_sharpening").row;
  const read = (tag) => control.element.children.find((child) => child.tag === tag);
  control.show("Profile", choices, { value: "1.0", text: "100%", about: "" });
  assert.equal(read("output").textContent, "100%");
  assert.equal(read("input").valueAsNumber, 10);
  assert.equal(read("input").getAttribute("aria-valuetext"), "Profile (100%)");
  press(0);
  assert.deepEqual(picks, ["1.0"]);
  // A pick of the player's own comes back with the button.
  control.show("0.3", choices, { value: "1.0", text: "100%", about: "" });
  control.show("Profile", choices, { value: "1.0", text: "100%", about: "" });
  read("button").dispatchEvent(new Event("click"));
  assert.deepEqual(picks, ["1.0", "0.3"]);
});
