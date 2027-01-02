import "./dom.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { levelOf, offers } from "../src/areas/mcp/rules.ts";
import { snippets } from "../src/areas/mcp/snippets.ts";

globalThis.window = new EventTarget();
const { assistantsCard } = await import("../src/areas/mcp/card.ts");
const { preview } = await import("../src/areas/mcp/preview.ts");

const claude = { id: "claude", state: "free", level: null, file: ".claude.json" };
const codex = { id: "codex", state: "missing", level: null, file: "config.toml" };
const program = String.raw`C:\My Games\jaxe-launcher.exe`;
const added = (level) => ({ ...claude, state: "added", level });

/** The card with these assistants, and what it asked of the backend. */
function card(...clients) {
  const did = [];
  const app = {
    facts: { known: clients.length ? { mcp: { clients, program } } : {} },
    settings: { state: "ready" },
    run: (name) => void did.push([name]),
    job: async (name, input) => void did.push([name, input]),
  };
  const view = assistantsCard(app);
  view.sync();
  did.splice(0);
  const shown = (...next) => ((app.facts.known = { mcp: { clients: next, program } }), view.sync());
  const byHand = view.element.all((e) => e.tag === "details")[0];
  const buttons = () => view.element.all((e) => e.className?.startsWith("button") && !e.hidden).filter((e) => !byHand.all((inside) => inside === e).length);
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

test("the part for doing it by hand follows the level and the assistant, and copies what it shows", async () => {
  const { app, view, shown } = card(claude, codex);
  const copied = [];
  const toasts = [];
  app.toast = (text) => toasts.push(text);
  Object.defineProperty(globalThis, "navigator", { configurable: true, value: { clipboard: { writeText: async (text) => void copied.push(text) } } });
  const [part] = view.element.all((e) => e.tag === "details");
  const texts = () => part.all((e) => e.tag === "pre").map((e) => e.text);
  assert.match(texts()[0], /^claude mcp add .* -Mcp Settings$/);
  shown(added("Play"), codex);
  assert.match(texts()[0], / -Mcp Play$/);
  const [kept] = part.all((e) => e.tag === "pre");
  shown(added("Play"), codex);
  assert.equal(part.all((e) => e.tag === "pre")[0], kept, "nothing new is drawn for the same text");
  const choose = (value) => part.all((e) => e.dataset.value === value)[0].dispatchEvent(new Event("click"));
  choose("Codex");
  assert.match(texts()[1], /^\[mcp_servers\.jaxe\]/);
  part.all((e) => e.className?.startsWith("button"))[1].dispatchEvent(new Event("click"));
  await new Promise(setImmediate);
  assert.deepEqual([copied, toasts], [[texts()[1]], ["Copied"]]);
  navigator.clipboard.writeText = async () => {
    throw new Error("no");
  };
  part.all((e) => e.className?.startsWith("button"))[0].dispatchEvent(new Event("click"));
  await new Promise(setImmediate);
  assert.match(toasts[1], /Select the text/);
  // A path that is no text cannot be written into any of them.
  app.facts.known = { mcp: { clients: [claude, codex], program: "" } };
  view.sync();
  assert.equal(part.hidden, true);
  view.close();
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

test("what to add by hand is what the assistants' own commands and files take", () => {
  const texts = (kind, path = program) => snippets(kind, path, "Read").map(({ text }) => text);
  const [command, file] = texts("claude");
  assert.equal(command, String.raw`claude mcp add --scope user jaxe "--" "C:\My Games\jaxe-launcher.exe" -Mcp Read`);
  assert.deepEqual(JSON.parse(file), { mcpServers: { jaxe: { type: "stdio", command: program, args: ["-Mcp", "Read"] } } });
  assert.deepEqual(texts("codex"), [
    String.raw`codex mcp add jaxe "--" "C:\My Games\jaxe-launcher.exe" -Mcp Read`,
    String.raw`[mcp_servers.jaxe]
command = 'C:\My Games\jaxe-launcher.exe'
args = ["-Mcp", "Read"]`,
  ]);
  assert.deepEqual(texts("other"), [file, program, "-Mcp Read"]);
});

test("a folder that a terminal would read as something else only gets the entry for the file", () => {
  for (const path of ["C:\\$HOME\\j.exe", "C:\\%TEMP%\\j.exe", "C:\\a`b\\j.exe", "C:\\\u201cx\u201d\\j.exe"]) {
    for (const kind of ["claude", "codex"]) assert.deepEqual(snippets(kind, path, "Read").map(({ label }) => label), [`mcp.manual.${kind}File`], path);
  }
  // TOML has no way to write this one between single quotes.
  assert.match(snippets("codex", "C:\\Tom's\\j.exe", "Read")[1].text, /command = "C:\\\\Tom's\\\\j\.exe"/);
});
