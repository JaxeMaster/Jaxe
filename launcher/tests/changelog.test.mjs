// The Changelog page.
import assert from "node:assert/strict";
import { test } from "node:test";
import "./dom.mjs";

const { changelogPage } = await import("../src/areas/updates/changelog.ts");

const tick = () => new Promise((resolve) => setImmediate(resolve));

test("both tabs are there, and the second one shows the releases", async () => {
  const asked = [];
  const releases = { loading: false, more: true, list: [{ id: "2026.12.10", age: "newer" }, { id: "2026.12.09", age: "same" }] };
  const run = async (name, input) => {
    asked.push([name, input]);
    return name === "updates.notes" ? { title: `jaxe ${input}`, day: "", text: "- A new thing" } : undefined;
  };
  const page = changelogPage({ facts: { known: { releases } }, run, version: "2026.12.09" });
  page.sync();
  const tabs = page.element.all(({ attributes }) => attributes.role === "radio" && attributes.type === "button").slice(0, 2);
  const state = () => tabs.map((tab) => [tab.text, tab.attributes["aria-checked"]]);
  assert.deepEqual(state(), [["Launcher Mods", "true"], ["Official Release", "false"]]);
  assert.ok(!page.element.text.includes("Older"), page.element.text);

  tabs[1].dispatchEvent(new Event("click"));
  await tick();
  assert.deepEqual(state(), [["Launcher Mods", "false"], ["Official Release", "true"]]);
  assert.deepEqual(asked, [["updates.notes", "2026.12.10"], ["updates.releases", "any"]]);
  assert.match(page.element.text, /jaxe 2026\.12\.10.*A new thing/);
});
