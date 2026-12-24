import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { allCards, searchEntries } from "../src/state/entries.ts";
import { setLanguage } from "../src/state/i18n.ts";
import { rows } from "../src/state/schema.ts";
import { near, normalize, searcher } from "../src/state/search.ts";

const find = (query) => searcher(searchEntries(allCards()))(query);
afterEach(() => setLanguage("English"));

test("every setting is found by its own name", () => {
  const search = searcher(searchEntries(allCards()));
  for (const { id, name } of searchEntries(allCards())) assert.ok(search(name).includes(id), name);
  assert.deepEqual(search("  "), []);
});

test("every typed word has to match, in the name, the help or the section", () => {
  assert.ok(find("vsync").includes("VSync"), "without the hyphen");
  assert.ok(find("overlay start").includes("Overlay"));
  assert.deepEqual(find("overlay zebra"), []);
  const wide = find("frame");
  const narrow = find("frame generation");
  assert.ok(narrow.length < wide.length && narrow.every((id) => wide.includes(id)));
});

test("words of the PowerShell launcher's search that are in no text still work", () => {
  assert.ok(find("starburst").includes("LensEffects"));
  assert.ok(find("dlss5").includes("AmdNrQuickNr"));
});

test("tools and fixes are found, after the settings", () => {
  const hits = find("shader");
  const firstCard = hits.findIndex((id) => id.includes("/"));
  assert.ok(firstCard > 0);
  assert.ok(hits.slice(0, firstCard).every((id) => rows.has(id)));
  assert.ok(hits.slice(firstCard).every((id) => id.includes("/")));
});

test("one typo is forgiven, but only when nothing matches as typed", () => {
  assert.ok(find("resolutoin").includes("Resolution"));
  assert.ok(near("resoltion", "resolution") && near("resolutiom", "resolution"));
  assert.ok(!near("fsr", "fsx") && !near("1440p", "1080p") && !near("window", "winter"));
});

test("the search is in the language of the window, with or without accents", async () => {
  await setLanguage("Deutsch");
  const german = searchEntries(allCards()).find(({ name }) => /[äöü]/.test(name));
  assert.ok(german);
  assert.ok(find(german.name).includes(german.id));
  assert.ok(find(normalize(german.name)).includes(german.id));
});
