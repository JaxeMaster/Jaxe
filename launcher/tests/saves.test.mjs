// What the lists of saves show of each slot.
import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { preview } from "../src/areas/saves/preview.ts";
import { setLanguage } from "../src/state/i18n.ts";
import "./dom.mjs";

const { slotLines } = await import("../src/areas/saves/sources.ts");

afterEach(() => setLanguage("English"));

const about = (title, percent, autosave = false) => ({ title, percent, saved: "2026-12-24 19:31", autosave });
const lines = (element) => element.children.map((line) => line.text);

test("a story save shows its title, completion and time, and the autosave is marked", async () => {
  const story = [
    { slot: "SARC0001", about: about("Gone Fishing", 3) },
    { slot: "SARC0015", about: about("(Autosave) Company Cars", 70.3, true) },
  ];
  const shown = slotLines({ slots: "SARC0001, SARC0015", story });
  assert.deepEqual(lines(shown), ["Gone Fishing3% complete · 2026-12-24 19:31", "(Autosave) Company CarsAutosave70.3% complete · 2026-12-24 19:31"]);
  await setLanguage("Deutsch");
  const german = lines(slotLines({ slots: "SARC0001, SARC0015", story }));
  assert.match(german[1], /Autosave70,3\s%\sabgeschlossen · 2026-12-24 19:31$/);
});

test("a save that says nothing about itself is named by its slot", () => {
  const story = [
    { slot: "SARC0001", about: null },
    { slot: "SARC0002", about: about("Day Release", 100) },
  ];
  assert.deepEqual(lines(slotLines({ slots: "SARC0001, SARC0002", story })), ["SARC0001", "Day Release100% complete · 2026-12-24 19:31"]);
  // None of them does, or there is no story: the line of the PowerShell launcher.
  assert.equal(slotLines({ slots: "SARC0001", story: [story[0]] }).text, "Slots  SARC0001");
  assert.equal(slotLines({ slots: "Player", story: [] }).text, "Slots  Player");
});

test("a title is put in as text, never as markup", () => {
  const title = "<img src=x onerror=alert(1)>";
  const shown = slotLines({ slots: "SARC0001", story: [{ slot: "SARC0001", about: about(title, 1) }] });
  const [found] = shown.all((element) => element.className === "saves-title");
  assert.deepEqual(found.children, [title]);
  assert.equal(shown.all((element) => element.tag === "img").length, 0);
});

test("the preview's lists have a line for each story slot they name", () => {
  for (const restore of [true, false]) {
    for (const { slots, story } of preview.actions.sources({ restore }).items) {
      assert.equal(story.map(({ slot }) => slot).join(", "), slots);
      // As the backend cuts them.
      assert.deepEqual(story.filter(({ about }) => about && [...about.title].length > 60), []);
    }
  }
});
