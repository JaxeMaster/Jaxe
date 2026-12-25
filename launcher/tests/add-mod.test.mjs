import assert from "node:assert/strict";
import { test } from "node:test";
import { Element } from "./dom.mjs";

const { followAdds, reviewBody, sizeText } = await import("../src/areas/addons/add.ts");
const { FactStore } = await import("../src/state/facts.ts");

const plan = {
  id: 7,
  source: "Foo.zip",
  size: 2048,
  sha256: "A".repeat(64),
  mods: [{ name: "Foo.dll", size: 1536, version: "1.2.0.0", product: "Foo", sha256: "B".repeat(64) }],
  with: ["Foo\\", "Foo.ini"],
  files: 3,
  bytes: 5 * 1024 * 1024,
  replaces: [],
  shared: [],
  shadows: [],
  off: [],
};

test("sizes are written as a person reads them", () => {
  assert.deepEqual([0, 1023, 1024, 1025, 1024 ** 2, 1.5 * 1024 ** 3].map(sizeText), ["0 B", "1023 B", "1 KB", "2 KB", "1.0 MB", "1.50 GB"]);
});

test("the look at a file shows its name, size, version, product and hashes, and warns", () => {
  const text = reviewBody(plan, false, new Element("input")).text;
  for (const part of ["Foo.zip", "2 KB", "A".repeat(64), "Foo.dll", "1.2.0.0", "B".repeat(64), "Foo\\, Foo.ini", "3 files, 5.0 MB", "A mod is a program that runs inside the game", "I trust this file"]) {
    assert.ok(text.includes(part), part);
  }
  for (const part of ["replaced for good", "same name", "turned off", "is off"]) assert.ok(!text.includes(part), part);

  // A single mod is the file itself, and what its version resource does not say is said to be missing.
  const single = { ...plan, source: "Bar.asi", sha256: "C".repeat(64), mods: [{ name: "Bar.asi", size: 10, version: "", product: "", sha256: "C".repeat(64) }], with: [], files: 1 };
  const alone = reviewBody(single, false, new Element("input")).text;
  assert.equal(alone.split("C".repeat(64)).length, 2);
  assert.equal(alone.split("not stated").length, 3);
  assert.ok(!alone.includes("go into the mods folder"));
});

test("one file is counted as one, and a file that another mod uses too is named", () => {
  const text = reviewBody({ ...plan, files: 1, bytes: 10, shared: [["common.dll", "Other.asi"]] }, false, new Element("input")).text;
  assert.ok(text.includes("1 file, 10 B, goes into the mods folder."), text);
  assert.ok(text.includes("common.dll came with Other.asi too"), text);
});

test("what an add would replace, hide or leave turned off is said before it", () => {
  const busy = { ...plan, replaces: ["mods\\Foo.dll"], shadows: ["C:\\Games\\jaxe\\bin\\mods\\Foo.dll"], off: ["Foo.dll"] };
  const text = reviewBody(busy, true, new Element("input")).text;
  for (const part of ["replaced for good:mods\\Foo.dll", "C:\\Games\\jaxe\\bin\\mods\\Foo.dll", "Foo.dll is turned off under Installed mods", "Mods (mods folder) is off"]) assert.ok(text.includes(part), part);
});

test("each look at a file opens its dialog once, also after the window was built again", () => {
  const facts = new FactStore({});
  const app = { facts };
  const opened = [];
  const show = (_, { id }) => opened.push(id);
  const first = new AbortController();
  followAdds(app, first.signal, show);
  facts.receive("addons", { adding: null });
  facts.receive("addons", { adding: plan });
  facts.receive("hardware", {});
  facts.receive("addons", { adding: plan });
  assert.deepEqual(opened, [7]);
  first.abort();
  facts.receive("addons", { adding: { ...plan, id: 8 } });
  assert.deepEqual(opened, [7]);
  followAdds(app, new AbortController().signal, show);
  assert.deepEqual(opened, [7, 8]);
  facts.receive("addons", { adding: null });
  facts.receive("addons", { adding: { ...plan, id: 9 } });
  assert.deepEqual(opened, [7, 8, 9]);
});
