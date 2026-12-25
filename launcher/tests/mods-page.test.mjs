// The list of installed mods and the list to find some, on the Mods page.
import assert from "node:assert/strict";
import { test } from "node:test";
import "./dom.mjs";
import discover from "../schema/discover.json" with { type: "json" };
import catalog from "../schema/addons.json" with { type: "json" };
import { preview } from "../src/areas/addons/preview.ts";
import { has } from "../src/state/i18n.ts";

globalThis.window = new EventTarget();
const { findCard, matching } = await import("../src/areas/addons/find.ts");
const { installedCard } = await import("../src/areas/addons/installed.ts");

const ids = (query, kind = "all") => matching(query, kind).map(({ id }) => id);

test("mods are found by name, author, file and what they do", () => {
  assert.deepEqual(ids(""), discover.map(({ id }) => id));
  assert.equal(ids("drivecam")[0], "fp-drivecam");
  assert.deepEqual(ids("ACDevkit"), []);
  assert.equal(ids("keiranross")[0], "lightbar");
  assert.equal(ids("open_access.luau")[0], "open-all-interiors");
  assert.ok(ids("camera").includes("simple-camera") && ids("camera").includes("fp-drivecam"));
  assert.deepEqual(ids("no such mod"), []);
});

test("the kind narrows the list, with and without a search", () => {
  const [mods, vise] = [ids("", "mods"), ids("", "vise")];
  assert.deepEqual([...mods, ...vise].sort(), ids("").sort());
  assert.ok(mods.includes("vimenu") && vise.includes("lightbar"));
  assert.deepEqual(ids("lightbar", "mods"), []);
});

test("every mod to find says what it does, and is not one Jaxe installs itself", () => {
  const own = new Set(catalog.mods.map(({ repo }) => repo.toLowerCase()));
  for (const { id, repo } of discover) {
    assert.ok(has(`discover.${id}`), id);
    assert.ok(!own.has(repo.toLowerCase()), repo);
  }
});

test("the page names a mod to the backend by its id only", () => {
  const asked = [];
  const card = findCard({ run: async (...call) => void asked.push(call), facts: { known: { addons: { found: ["vimenu"] } } } });
  card.sync();
  const [first] = card.element.all(({ tag, attributes }) => tag === "button" && attributes["aria-label"]?.includes(discover[0].name));
  first.dispatchEvent(new Event("click"));
  assert.deepEqual(asked, [["addons.openFound", { key: discover[0].id }]]);
  const there = card.element.all(({ tag, className }) => tag === "span" && className?.startsWith("chip"));
  assert.equal(there.filter(({ hidden }) => !hidden).length, 1);
});

test("the preview's switch changes one mod and keeps its number", async () => {
  let fact;
  const world = { values: { Mods: "On" }, fact: (_, value) => (fact = value), change: () => {} };
  preview.refresh(world);
  const before = fact.installed.mods;
  const off = before.find(({ name }) => name === "night-traffic.asi");
  assert.equal(off.on, false);
  preview.actions.switchMod({ id: off.id, on: true }, world);
  assert.deepEqual(fact.installed.mods.map((mod) => (mod.id === off.id ? { ...mod, on: false, loads: false } : mod)), before);
  assert.throws(() => preview.actions.switchMod({ id: 99, on: true }, world));
});

test("the count takes in mods without a switch, and only a file that stops the game is said to stop it", () => {
  const mod = (id, on, loads) => ({ id, name: `${id}.dll`, folder: "mods", size: 1, version: "", product: "", on, why: null, own: on !== null, loads });
  const shown = (installed) => {
    const card = installedCard({ run: async () => {}, facts: { known: { addons: { installed } } }, settings: { values: { Mods: "On" } } });
    card.sync();
    return card.element.text;
  };
  const mods = [mod(1, null, true), mod(2, true, true), mod(3, false, false)];
  assert.ok(shown({ mods, broken: null, stops: false }).includes("2 of 3 load"));
  const broken = [{ key: "addons.orderInvalid", args: ["order.ini", "a.dll=yes"] }];
  assert.ok(shown({ mods, broken, stops: true }).includes("the game loads no mods"));
  const one = shown({ mods, broken, stops: false });
  assert.ok(one.includes("still loads the other mods") && !one.includes("loads no mods") && !one.includes("None of them"), one);
});

test("the folders are looked at when the page opens and when the window comes back, and no more once it is closed", () => {
  const asked = [];
  const card = installedCard({ run: async (name) => void asked.push(name), facts: { known: {} }, settings: { values: {} } });
  assert.deepEqual(asked, ["addons.look"]);
  window.dispatchEvent(new Event("focus"));
  assert.equal(asked.length, 2);
  card.close();
  window.dispatchEvent(new Event("focus"));
  assert.equal(asked.length, 2);
});
