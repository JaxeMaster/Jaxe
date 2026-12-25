import assert from "node:assert/strict";
import { test } from "node:test";
import { defaults, rows } from "../src/state/schema.ts";
import { availability, changesFor, choices, isChanged, isOn, resetChanges, shown, withSwitch } from "../src/state/values.ts";
import { themeOf } from "../src/theme/theme.ts";
import { sources } from "./sources.mjs";

const row = (key) => rows.get(key).row;

test("a row shows the saved value whatever its case or star, and the first choice for an unknown one", () => {
  assert.equal(shown(row("Window"), { Window: "windowed" }), "Windowed");
  assert.equal(shown(row("Window"), { Window: "Sideways" }), row("Window").choices[0]);
  assert.equal(shown(row("Window"), {}), defaults.Window);
  for (const { row: any } of rows.values()) {
    for (const choice of any.choices) assert.equal(shown(any, { ...defaults, ...changesFor(any, choice) }), choice, `${any.key}=${choice}`);
  }
});

test("Resolution stands for two keys", () => {
  const resolution = row("Resolution");
  const wide = resolution.choices.find((choice) => choice.startsWith("3440x1440"));
  assert.deepEqual(changesFor(resolution, wide), { Resolution: "Profile", Ultrawide: wide });
  assert.equal(shown(resolution, { Resolution: "1080p", Ultrawide: wide }), wide);
  assert.deepEqual(changesFor(resolution, "1080p"), { Resolution: "1080p", Ultrawide: "Off" });
  assert.equal(shown(resolution, { Resolution: "1080p", Ultrawide: "Off" }), "1080p");
});

// A deliberate difference: in jaxe.ps1 an ultrawide size stays through "Reset tab" and "Back to default", because Set-Val
// puts it back into the row before Read-Form reads the row. tests/rows.test.mjs shows that with its real code.
test("resetting Resolution also turns an ultrawide size off", () => {
  const resolution = row("Resolution");
  const wide = { Resolution: "Profile", Ultrawide: resolution.choices.at(-1) };
  assert.equal(shown(resolution, wide), wide.Ultrawide);
  assert.equal(isChanged(resolution, wide), true);
  for (const reset of [resetChanges([resolution]), changesFor(resolution, resolution.base)]) {
    assert.deepEqual(reset, { Resolution: "Profile", Ultrawide: "Off" });
    assert.equal(shown(resolution, reset), "Profile");
    assert.equal(isChanged(resolution, reset), false);
  }
});

test("values typed by hand count whatever their case, as in PowerShell", () => {
  assert.equal(shown(row("Resolution"), { Resolution: "1440p", Ultrawide: "off" }), "1440p");
  assert.equal(isOn({ AutoHideHelp: "on" }, "AutoHideHelp"), true);
  assert.equal(isOn({ AutoHideHelp: "OFF" }, "AutoHideHelp"), false);
  assert.equal(isOn({}, "AutoHideHelp"), false);
  assert.equal(themeOf("gold").name, "Gold");
  // Comparing a setting with === would bring this back.
  const compared = sources().join("\n").match(/values\.\w+ [!=]== "/g);
  assert.equal(compared, null);
});

test("a stream budget set by hand joins the list and is not lost", () => {
  const budget = row("StreamBudget");
  for (const value of ["1650", "1650 MB"]) {
    assert.ok(choices(budget, { StreamBudget: value }).includes("1650 MB"));
    assert.equal(shown(budget, { StreamBudget: value }), "1650 MB");
  }
  assert.deepEqual(choices(budget, { StreamBudget: "0" }), budget.choices);
});

test("theme and language are never counted or reset, other rows are", () => {
  assert.equal(isChanged(row("Theme"), { Theme: "Gold" }), false);
  assert.equal(isChanged(row("Overlay"), { Overlay: "On" }), defaults.Overlay === "Off");
  assert.equal(isChanged(row("Overlay"), { Overlay: defaults.Overlay }), false);
  const reset = resetChanges([row("Theme"), row("Language"), row("Overlay"), row("Resolution")]);
  assert.deepEqual(reset, { Overlay: row("Overlay").base, Resolution: row("Resolution").base, Ultrawide: "Off" });
});

test("rows that would do nothing are off and say why", () => {
  const quality = row("UpscaleQuality");
  assert.deepEqual(availability(quality, { Upscaler: "Off" }, false), { enabled: false, resets: true });
  assert.equal(availability(quality, { Upscaler: "FSR" }, false).enabled, true);
  const optimizer = row("ShaderOptimizer");
  assert.equal(availability(optimizer, { Extra: "JAXE_A=1; jaxe_probe_opt=1" }, false).why, "probe.override");
  assert.equal(availability(optimizer, { Extra: "JAXE_PROBE_OPTIONAL=1" }, false).enabled, true);
  assert.equal(availability(optimizer, { Engine: "RX 6000 build" }, true).why, "probe.newest");
  assert.equal(availability(optimizer, { Engine: "RX 6000 build" }, false).enabled, true);
});

test("a switch goes into Advanced switches once and the others stay", () => {
  assert.equal(withSwitch("", "JAXE_A", "1"), "JAXE_A=1");
  assert.equal(withSwitch("JAXE_A=1; JAXE_AB=2 ;jaxe_a=3", "JAXE_A", "4"), "JAXE_AB=2;JAXE_A=4");
});
