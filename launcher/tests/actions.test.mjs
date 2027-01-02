// What runs although an edit could not be saved, and what stops.
import assert from "node:assert/strict";
import { test } from "node:test";
import { runner, WITHOUT_SETTINGS } from "../src/shell/actions.ts";
import { Settings } from "../src/state/settings.ts";
import { t } from "../src/state/i18n.ts";
import { readFileSync, readdirSync } from "node:fs";
import { sources } from "./sources.mjs";

/** `run` over settings whose file another program can hold, with what reached the backend and what the player was told. */
function open() {
  const file = { VSync: "Off", Extra: "" };
  let serial = 1;
  const held = { why: undefined };
  const settings = new Settings({ serial, state: "ready", values: { ...file } }, async (changes) => {
    if (held.why) throw held.why;
    Object.assign(file, changes);
    return { serial: ++serial, state: "ready", values: { ...file } };
  });
  const ran = [];
  const told = [];
  const bridge = { preview: false, run: async (name) => (ran.push([name, { ...file }]), 7) };
  const run = runner({ bridge, settings, toast: (text) => told.push(text), fail: (lines) => told.push(lines) });
  return { settings, file, held, ran, told, run };
}

test("Play does not start the game while an edit is not in jaxe.ini, and says why", async () => {
  for (const [why, text] of [["busy", "app.saveBusy"], ["failed", "app.saveFailed"], [new Error("lost"), "app.saveFailed"]]) {
    const { settings, held, ran, told, run } = open();
    held.why = why;
    settings.edit({ VSync: "On" });
    assert.equal(await run("start.play"), undefined);
    assert.deepEqual([ran, told, settings.values.VSync], [[], [t(text)], "On"]);

    // "Try again" once the other program is done, then Play.
    held.why = undefined;
    assert.equal(await settings.flush(), true);
    assert.equal(await run("start.play"), 7);
    assert.deepEqual([ran, told.length], [[["start.play", { VSync: "On", Extra: "" }]], 1]);
  }
});

test("Play starts at once with the edit saved first", async () => {
  const { settings, ran, told, run } = open();
  settings.edit({ VSync: "On" });
  assert.equal(await run("start.play"), 7);
  assert.deepEqual([ran, told], [[["start.play", { VSync: "On", Extra: "" }]], []]);
});

test("an action that works with the settings or changes them stops, a job too", async () => {
  for (const name of ["play.saveSlot", "play.loadSlot", "transfer.export", "launch.info", "tune.tune", "fixes.apply", "controls.keys", "themes.use", "updates.install", "new.action"]) {
    const { settings, held, ran, told, run } = open();
    held.why = "busy";
    settings.edit({ VSync: "On" });
    assert.equal(await run(name), undefined, name);
    assert.deepEqual([ran, told], [[], [t("app.saveBusy")]], name);
  }
});

test("looking something up and opening a folder go on, and what the window does by itself stops without a word", async () => {
  const { settings, held, ran, told, run } = open();
  held.why = "busy";
  settings.edit({ VSync: "On" });
  // The last two take a theme away that may have made the window unusable.
  const go = ["play.look", "addons.look", "addons.switchMod", "addons.openFound", "updates.releases", "reports.open", "themes.read", "themes.back", "themes.reset"];
  for (const name of go) assert.equal(await run(name), 7, name);
  assert.equal(await run("start.sync"), undefined);
  assert.deepEqual([ran.map(([name]) => name), told], [go, []]);
});

test("Play does not start without a switch the player did not allow", async () => {
  const { settings, held, ran, told, run } = open();
  settings.edit({ VSync: "On", Extra: "JAXE_LOG=D:\\log" });
  const first = run("start.play");
  held.why = "refused";
  assert.equal(await first, undefined);
  // The window says that the value was not accepted when it goes back, see main.ts.
  assert.deepEqual([ran, told, settings.values, settings.error], [[], [], { VSync: "On", Extra: "" }, "refused"]);
  held.why = undefined;
  assert.equal(await run("start.play"), 7);
});

test("every action that runs without the settings is one the window has and the backend knows", () => {
  const window = sources().join("\n");
  const dir = (area) => new URL(`../src-tauri/src/${area}/`, import.meta.url);
  const backend = (area) => readdirSync(dir(area), { recursive: true }).filter((file) => file.endsWith(".rs")).map((file) => readFileSync(new URL(file, dir(area)), "utf8")).join("\n");
  for (const name of WITHOUT_SETTINGS) {
    const [area, action] = name.split(".");
    assert.ok(window.includes(`"${name}"`), `${name} is not run by the window`);
    assert.ok(backend(area).includes(`"${action}"`), `${name} is not an action of ${area}`);
  }
  // Git may check it out with the line ends of Windows.
  const shell = readFileSync(new URL("../src/shell/shell.ts", import.meta.url), "utf8").replaceAll("\r\n", "\n");
  assert.match(shell, /const run = runner\(\{ bridge, settings,/, "the window runs its actions through this");
  assert.match(shell, /const app: App = \{[^}]*\n    run,\n    job: async \(name, input\) => \{\n      const id = await run</, "jobs too");
});

test("no action that runs without the settings starts a job or is known to use jaxe.ini", () => {
  const code = sources().join("\n");
  for (const name of WITHOUT_SETTINGS) assert.ok(!code.includes(`job("${name}"`), `${name} is a job`);
  // Read in src-tauri/src: these read settings to do their work, or write them.
  for (const name of ["start.play", "start.sync", "launch.info", "play.saveSlot", "play.loadSlot", "play.profile", "play.openGame", "hardware.open", "controls.keys", "controls.pad", "themes.use", "themes.keep", "themes.look", "themes.rename", "themes.save", "themes.duplicate", "tune.undo", "fixes.flicker", "transfer.export", "transfer.shortcut"]) {
    assert.ok(!WITHOUT_SETTINGS.has(name), name);
  }
});
