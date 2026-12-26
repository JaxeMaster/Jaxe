import assert from "node:assert/strict";
import test from "node:test";
import { Jobs } from "../src/state/jobs.ts";

globalThis.window = new EventTarget();
const { area } = await import("../src/areas/start/index.ts");
const { preview } = await import("../src/areas/start/preview.ts");

/** What the area uses of the window, and what it did with it. */
function app(game, state = "ready") {
  const did = [];
  return {
    did,
    settings: { state },
    facts: { known: { game } },
    jobs: new Jobs(),
    run: (name) => did.push(name),
    job: (name) => did.push(name),
    show: (page) => did.push(`page ${page}`),
  };
}

const waiting = { folder: "ok", running: false, since: null };
const tools = ["Preview Launch", "Resume Previous Launch"];

test("a reviewed start waits until the game is closed", () => {
  for (const name of tools) {
    const tool = area.tools[name];
    assert.equal(tool.blocked(app(undefined)), undefined);
    assert.equal(tool.blocked(app(waiting)), undefined);
    assert.ok(tool.blocked(app({ ...waiting, running: true, since: 1 })), name);
  }
  const now = app(waiting);
  tools.forEach((name) => area.tools[name].run(now));
  assert.deepEqual(now.did, ["start.preview", "start.resume"]);
});

test("changes from the game are read when the window opens and comes back", () => {
  const now = app(waiting);
  const end = new AbortController();
  area.start(now, end.signal);
  window.dispatchEvent(new Event("focus"));
  assert.deepEqual(now.did, ["start.sync", "start.sync"]);
  end.abort();
  window.dispatchEvent(new Event("focus"));
  assert.equal(now.did.length, 2);
});

test("without an install there is nothing to read", () => {
  const now = app(waiting, "none");
  const end = new AbortController();
  area.start(now, end.signal);
  end.abort();
  assert.deepEqual(now.did, []);
});

test("play without a game opens the page with the folder", () => {
  for (const [folder, name, page] of [
    ["ok", "start.play", false],
    ["none", "start.play", true],
    ["missing", "start.play", true],
    ["none", "tune.run", false],
  ]) {
    const now = app({ ...waiting, folder });
    const end = new AbortController();
    area.start(now, end.signal);
    now.jobs.receive({ type: "started", id: 1, name });
    assert.equal(now.did.includes("page Play"), page, `${folder} ${name}`);
    end.abort();
  }
});

test("the sample of a launch shows invented folders only", async () => {
  const asked = [];
  const world = { job: (_, work) => work({ ask: async (question) => (asked.push(question), 1) }) };
  await preview.actions.preview(null, world);
  const [{ kind, lines }] = asked;
  assert.equal(kind, "listing");
  const folders = lines[1].args[0].match(/[A-Z]:\\[^\\]+/g);
  assert.deepEqual([...new Set(folders)], ["C:\\Games"]);
});
