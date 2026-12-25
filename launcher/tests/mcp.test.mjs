import "./dom.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { levelOf, offers } from "../src/areas/mcp/rules.ts";

globalThis.window = new EventTarget();
const { assistantsCard } = await import("../src/areas/mcp/card.ts");
const { preview } = await import("../src/areas/mcp/preview.ts");

const claude = { id: "claude", state: "free", level: null, file: ".claude.json" };
const codex = { id: "codex", state: "missing", level: null, file: "config.toml" };
const added = (level) => ({ ...claude, state: "added", level });

/** The card with these assistants, and what it asked of the backend. */
function card(...clients) {
  const did = [];
  const app = {
    facts: { known: clients.length ? { mcp: { clients } } : {} },
    settings: { state: "ready" },
    run: (name) => void did.push([name]),
    job: async (name, input) => void did.push([name, input]),
  };
  const view = assistantsCard(app);
  view.sync();
  did.splice(0);
  const shown = (...next) => ((app.facts.known = { mcp: { clients: next } }), view.sync());
  const buttons = () => view.element.all((e) => e.attributes.class !== "combo" && e.className?.startsWith("button") && !e.hidden);
  const press = (button) => button.dispatchEvent(new Event("click"));
  return { app, did, view, shown, buttons, press };
}

test("an assistant has the buttons that do something, and what is added can always be removed", () => {
  const wanted = "Settings";
  const all = Object.fromEntries(["missing", "free", "moved", "other", "unreadable"].map((state) => [state, offers({ ...claude, state }, wanted)]));
  assert.deepEqual(all, { missing: [], free: ["add"], moved: ["update", "remove"], other: ["add"], unreadable: [] });
  assert.deepEqual(offers(added("Settings"), wanted), ["remove"]);
  assert.deepEqual(offers(added("Read"), wanted), ["update", "remove"]);
});

test("the level is the player's pick, else the one that is added, else to change settings", () => {
  assert.equal(levelOf([claude, codex], undefined), "Settings");
  assert.equal(levelOf([codex, added("Play")], undefined), "Play");
  assert.equal(levelOf([codex, added("Play")], "Read"), "Read");
  assert.equal(levelOf([{ ...claude, state: "moved", level: "Play" }], undefined), "Settings");
});

test("the card says how it is with each assistant and asks for what its button names", () => {
  const { view, did, shown, buttons, press } = card(claude, codex);
  assert.match(view.element.text, /Claude CodeNot addedAdd/);
  assert.match(view.element.text, /Codex was not found on this PC/);
  assert.equal(buttons().length, 1);
  press(buttons()[0]);
  shown(added("Settings"), { ...codex, state: "free" });
  assert.match(view.element.text, /Claude CodeAddedRemove/);
  buttons().forEach(press);
  shown({ ...claude, state: "unreadable" }, { ...codex, state: "moved" });
  assert.match(view.element.text, /Its file \.claude\.json cannot be read/);
  assert.equal(buttons().length, 2);
  buttons().forEach(press);
  assert.deepEqual(did, [
    ["mcp.add", { client: "claude", level: "Settings" }],
    ["mcp.remove", { client: "claude" }],
    ["mcp.add", { client: "codex", level: "Settings" }],
    ["mcp.add", { client: "codex", level: "Settings" }],
    ["mcp.remove", { client: "codex" }],
  ]);
  view.close();
});

test("the card is gone until it is known which assistants there are", () => {
  const { view, shown } = card();
  assert.equal(view.element.hidden, true);
  shown(claude, codex);
  assert.equal(view.element.hidden, false);
  view.close();
});

test("the card looks again when the window comes back, and no longer once it is closed", () => {
  const { app, view, did } = card(claude, codex);
  window.dispatchEvent(new Event("focus"));
  assert.deepEqual(did, [["mcp.look"]]);
  // Without a jaxe folder the backend has nobody to ask, and would say so in a message.
  app.settings.state = "none";
  window.dispatchEvent(new Event("focus"));
  assert.equal(did.length, 1);
  app.settings.state = "ready";
  view.close();
  window.dispatchEvent(new Event("focus"));
  assert.equal(did.length, 1);
});

test("another level goes to the assistants that have the launcher, and to those added later", async () => {
  const { view, did, shown, buttons, press } = card(claude, { ...codex, state: "moved", level: "Read" });
  const [combo] = view.element.all((e) => e.className === "combo");
  const down = () => combo.dispatchEvent(Object.assign(new Event("keydown"), { key: "ArrowDown" }));
  down();
  await new Promise(setImmediate);
  assert.match(view.element.text, /Also start and stop the game/);
  assert.deepEqual(did, []);
  press(buttons()[0]);
  shown(added("Play"), codex);
  // Two steps up at once: only where it ends counts.
  for (const _ of [1, 2]) combo.dispatchEvent(Object.assign(new Event("keydown"), { key: "ArrowUp" }));
  await new Promise(setImmediate);
  assert.deepEqual(did, [
    ["mcp.add", { client: "claude", level: "Play" }],
    ["mcp.level", { level: "Read" }],
  ]);
  // When that did not work, the row says what is still so.
  assert.match(view.element.text, /Added with another choice: Also start and stop the gameUpdateRemove/);
  view.close();
});

test("the preview adds, changes and removes like the backend", async () => {
  let known = preview.facts.mcp;
  const world = { fact: (_, value) => (known = value), job: (_, work) => work({ pause: async () => {} }) };
  const states = () => known.clients.map(({ state, level }) => `${state} ${level}`);
  assert.equal((await preview.actions.add({ client: "codex", level: "Read" }, world)).key, "mcp.added");
  await preview.actions.level({ level: "Play" }, world);
  assert.deepEqual(states(), ["added Play", "added Play"]);
  await preview.actions.remove({ client: "claude" }, world);
  assert.deepEqual(states(), ["free null", "added Play"]);
});
