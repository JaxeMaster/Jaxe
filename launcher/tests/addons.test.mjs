import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { followSwitches, mods } from "../src/areas/addons/catalog.ts";
import { preview } from "../src/areas/addons/preview.ts";
import { withMenuKey } from "../src/areas/addons/rules.ts";
import { adjust, hint, helpParagraphs, setLanguage, t } from "../src/state/i18n.ts";
import { rows, schema } from "../src/state/schema.ts";
import { Settings } from "../src/state/settings.ts";

afterEach(() => setLanguage("English"));

test("every community mod of the catalogue has its switch on the Mods page", () => {
  for (const { key } of mods) assert.equal(rows.get(key)?.section.title, "Community mods", key);
  const others = schema.pages.find((page) => page.key === "Mods").sections.at(-1).rows.map(({ key }) => key);
  assert.deepEqual(others.filter((key) => !mods.some((mod) => mod.key === key)), ["AddAutoUpdate"]);
});

test("the mod menu's texts name the key that opens it now, in every language", async () => {
  let key;
  for (const text of ["lbl.ModMenu", "help.ModMenu"]) adjust(text, (own) => withMenuKey(text, own, key));
  for (const { name } of schema.languages) {
    await setLanguage(name);
    for (key of [undefined, "F5", "$&"]) {
      const shown = key ?? "Insert";
      assert.ok(t("lbl.ModMenu").includes(`(VISE, ${shown})`), `${name}: ${t("lbl.ModMenu")}`);
      const help = helpParagraphs("ModMenu").join("\n");
      assert.ok(help.includes(shown), `${name}: ${help}`);
      assert.equal(help.includes("Insert"), shown === "Insert", name);
    }
  }
  await setLanguage("English");
  key = "Home";
  assert.equal(hint("ModMenu"), "VISE mod menu and script extender (third-party, MIT; downloaded once).");
  assert.equal(t("lbl.Kerosene"), "Kerosene menu (F12)");
});

/** An app whose mods are the ones given; what it was asked for is in `asked`. */
function appWith(installed, out = null) {
  const values = Object.fromEntries(mods.map(({ key }) => [key, "Off"]));
  let serial = 1;
  const settings = new Settings({ serial, state: "ready", values }, async (changes) => ({ serial: ++serial, state: "ready", values: Object.assign(values, changes) }));
  const asked = [];
  let ends = [];
  const app = {
    settings,
    run: async (name, { key }) => (assert.equal(name, "addons.mod"), { key, version: installed.includes(key) ? "v1" : "", out }),
    job: (name, { key }) => new Promise((resolve) => (asked.push(`${name} ${key}`), ends.push(resolve))),
    toast: (text) => asked.push(text),
  };
  const later = () => new Promise((resolve) => setTimeout(resolve));
  const end = async () => (ends.shift()(true), await later());
  return { app, asked, later, end };
}

test("a stale radio switch cannot offer or fetch a mod", async () => {
  const { app, asked, later } = appWith([]);
  const stop = new AbortController();
  followSwitches(app, stop.signal);
  app.settings.edit({ AddSpotify: "On" });
  await later();
  app.settings.edit({ AddProne: "On" });
  await later();
  stop.abort();
  assert.deepEqual(asked, ["addons.update AddProne"]);
  assert.equal(rows.has("AddSpotify"), false);
  assert.equal(mods.some(({ key }) => key === "AddSpotify"), false);
});

test("a mod that is turned on is fetched when it is missing, one after the other", async () => {
  const { app, asked, later, end } = appWith(["AddProne"]);
  const stop = new AbortController();
  followSwitches(app, stop.signal);
  app.settings.edit({ AddProne: "On", AddEmotes: "On", AddGarage: "On", AddViceNet: "On", Kerosene: "On" });
  app.settings.edit({ AddHustling: "Off" });
  await later();
  assert.deepEqual(asked, ["addons.update AddEmotes"]);
  // Not wanted any more by the time it is its turn.
  app.settings.edit({ AddGarage: "Off" });
  await end();
  assert.deepEqual(asked, ["addons.update AddEmotes", "addons.update AddViceNet"]);
  await end();

  // Another program's change of the file does not start a download, nor does anything once the window is gone.
  app.settings.receive({ serial: 99, state: "ready", values: { ...app.settings.values, AddLeonida: "On" } });
  stop.abort();
  app.settings.edit({ AddContractor: "On" });
  await later();
  assert.equal(asked.length, 2);
});

test("a mod that is there but stays out of the game says why when it is turned on", async () => {
  const { app, asked, later } = appWith(["AddEmotes"], { key: "addons.out.vise", args: [] });
  const stop = new AbortController();
  followSwitches(app, stop.signal);
  app.settings.edit({ AddEmotes: "On" });
  await later();
  stop.abort();
  assert.deepEqual(asked, ["VI Emotes stays out of the game for now: it needs Mod menu (VISE) on."]);
});

test("the preview rejects stale radio actions before offering an install", () => {
  const world = { values: { AddSpotify: "On" } };
  for (const action of ["mod", "update", "delete"]) {
    assert.throws(() => preview.actions[action]({ key: "AddSpotify" }, world), { kind: "unknown" });
  }
});

test("in the preview a mod and a file go after a yes only", async () => {
  const facts = {};
  const ended = [];
  let answer;
  const stage = {
    ask: async ({ kind, buttons }) => (assert.deepEqual([kind, ...buttons.map(({ key }) => key)], ["warning", "ui.btn.No", "ui.btn.Yes"]), answer),
    cancel: () => {
      throw new Error("cancelled");
    },
  };
  const world = {
    values: { AddProne: "On" },
    change: (changes) => (Object.assign(world.values, changes), preview.refresh(world)),
    fact: (name, value) => (facts[name] = value),
    job: (name, work) => ended.push(work(stage)),
  };
  const prone = () => facts.addons.mods.find(({ key }) => key === "AddProne");
  const act = async (name, input) => (preview.actions[name](input, world), ended.pop());
  preview.refresh(world);
  assert.equal(prone().there, true);
  const files = [...preview.actions.files()];
  for (answer of [0, null]) {
    await assert.rejects(act("delete", { key: "AddProne" }), /cancelled/);
    await assert.rejects(act("deleteFile", { id: 1 }), /cancelled/);
  }
  assert.deepEqual([prone().there, world.values.AddProne, preview.actions.files()], [true, "On", files]);
  answer = 1;
  await act("delete", { key: "AddProne" });
  await act("deleteFile", { id: 1 });
  assert.deepEqual([prone().there, prone().version, world.values.AddProne], [false, "", "Off"]);
  assert.deepEqual(preview.actions.files(), files.toSpliced(1, 1));
  assert.throws(() => preview.actions.deleteFile({ id: files.length }, world));
});

test("in the preview a file is looked at first, and only that look can be added with the tick", async () => {
  const facts = {};
  const ended = [];
  const stage = { step: () => {}, pause: async () => {} };
  const world = { values: { Mods: "On" }, fact: (name, value) => (facts[name] = value), job: (name, work) => ended.push(work(stage)) };
  const act = async (name, input) => (preview.actions[name](input, world), ended.pop());
  preview.refresh(world);
  assert.equal(facts.addons.adding, null);
  assert.throws(() => preview.actions.addMod({ id: 1, sure: true }, world));
  await act("pickMod");
  preview.refresh(world);
  const { id, mods: [{ name }] } = facts.addons.adding;
  const before = [...preview.actions.files()];
  for (const bad of [{ id }, { id, sure: false }, { id, sure: "yes" }, { id: id + 1, sure: true }]) assert.throws(() => preview.actions.addMod(bad, world), JSON.stringify(bad));
  assert.deepEqual(preview.actions.files(), before);
  assert.deepEqual(await act("addMod", { id, sure: true }), { key: "addons.add.done", args: [name] });
  preview.refresh(world);
  assert.equal(facts.addons.adding, null);
  // Mod Order had it turned off, and an add leaves that alone.
  assert.deepEqual(preview.actions.order().filter((rule) => rule.name === name).map((rule) => rule.on), [false]);

  // Closing the dialog forgets the look, and only that one.
  await act("pickMod");
  preview.refresh(world);
  const next = facts.addons.adding.id;
  preview.actions.forgetMod({ id }, world);
  assert.equal(facts.addons.adding.id, next);
  preview.actions.forgetMod({ id: next }, world);
  assert.equal(facts.addons.adding, null);
});

test("the preview installs PandaMart v8 and needs VISE even with Mods on", async () => {
  const stage = { step: () => {}, pause: async () => {} };
  const world = { values: { AddPandaMart: "On", Mods: "On" }, job: (name, work) => work(stage) };
  const input = { key: "AddPandaMart" };
  await preview.actions.update(input, world);
  const known = () => preview.actions.mod(input, world);
  assert.equal(known().version, "v8");
  assert.deepEqual(known().out, { key: "addons.out.minimum", args: ["0.9.8"] });
  Object.assign(world.values, { Mods: "Off", ModMenu: "On" });
  assert.equal(known().out, null);
});
