import assert from "node:assert/strict";
import { test } from "node:test";
import { Settings } from "../src/state/settings.ts";

/** Settings over a pretend file whose saves the test answers itself. */
function open(values = { A: "1", B: "1" }) {
  const file = { ...values };
  let serial = 1;
  const saves = [];
  const snapshot = (state = "ready") => ({ serial: ++serial, state, values: { ...file } });
  const settings = new Settings({ serial, state: "ready", values: { ...file } }, (changes) => {
    const save = Promise.withResolvers();
    saves.push({ changes, reject: save.reject, done: () => (Object.assign(file, changes), save.resolve(snapshot())), resolve: save.resolve });
    return save.promise;
  });
  const updates = [];
  settings.subscribe(({ keys, from }) => updates.push([from, ...keys]));
  return { settings, saves, updates, file, snapshot };
}
const tick = () => new Promise((resolve) => setImmediate(resolve));

test("edits show at once and are saved together after a pause", async (context) => {
  context.mock.timers.enable({ apis: ["setTimeout"] });
  const { settings, saves, updates } = open();
  settings.edit({ A: "2" });
  settings.edit({ B: "2" });
  settings.edit({ B: "2" });
  assert.deepEqual(settings.values, { A: "2", B: "2" });
  assert.deepEqual(updates, [["user", "A"], ["user", "B"]]);
  assert.equal(saves.length, 0);
  context.mock.timers.tick(1000);
  assert.deepEqual(saves.map((save) => save.changes), [{ A: "2", B: "2" }]);
});

test("an edit made during a save is kept and saved next", async () => {
  const { settings, saves, file } = open();
  settings.edit({ A: "2" });
  const flushed = settings.flush();
  settings.edit({ A: "3" });
  saves[0].done();
  await tick();
  assert.equal(settings.values.A, "3");
  assert.deepEqual(saves[1].changes, { A: "3" });
  saves[1].done();
  assert.equal(await flushed, true);
  assert.deepEqual([settings.values.A, file.A], ["3", "3"]);
});

test("another program's changes arrive without touching what is being edited", async () => {
  const { settings, saves, updates, file, snapshot } = open();
  settings.edit({ A: "2" });
  Object.assign(file, { A: "7", B: "7" });
  settings.receive(snapshot());
  assert.deepEqual(settings.values, { A: "2", B: "7" });
  assert.deepEqual(updates.at(-1), ["outside", "B"]);
  const flushed = settings.flush();
  saves[0].done();
  await flushed;
  assert.deepEqual(settings.values, { A: "2", B: "7" });
  assert.deepEqual(updates.at(-1), ["status"], "an own save is not a change from outside");
  file.B = "8";
  settings.receive({ ...snapshot(), own: true });
  assert.deepEqual(updates.at(-1), ["launcher", "B"], "a tool of the launcher is not another program");
});

test("a notice that overtakes the answer to a save wins", async () => {
  const { settings, saves, file, snapshot } = open();
  settings.edit({ A: "2" });
  const flushed = settings.flush();
  file.A = "2";
  const answer = snapshot();
  file.A = "9";
  settings.receive(snapshot());
  assert.equal(settings.values.A, "2", "still being written");
  saves[0].resolve(answer);
  await flushed;
  assert.equal(settings.values.A, "9");
});

test("a save that cannot be written keeps the edit and goes through later", async () => {
  const { settings, saves, file, snapshot } = open();
  settings.edit({ A: "2" });
  let flushed = settings.flush();
  saves[0].reject("busy");
  assert.equal(await flushed, false);
  assert.deepEqual([settings.values.A, settings.error], ["2", "busy"]);

  file.B = "5";
  settings.receive(snapshot());
  assert.equal(saves.length, 2, "tried again once the file moved");
  flushed = settings.flush();
  saves[1].done();
  assert.equal(await flushed, true);
  assert.deepEqual([settings.error, file.A, file.B], [undefined, "2", "5"]);
});

test("a refused save goes back to what the file has", async () => {
  const { settings, saves, updates } = open();
  settings.edit({ A: "bad" });
  const flushed = settings.flush();
  saves[0].reject("refused");
  await flushed;
  assert.deepEqual([settings.values.A, settings.error], ["1", "refused"]);
  assert.deepEqual(updates.at(-1), ["status", "A"]);
});

test("without a readable file nothing can be edited", () => {
  const { settings, saves, snapshot } = open();
  settings.receive(snapshot("missing"));
  settings.edit({ A: "2" });
  assert.deepEqual([settings.editable, settings.values.A, saves.length], [false, "1", 0]);
  settings.receive(snapshot());
  assert.equal(settings.editable, true);
  const none = new Settings(null, () => assert.fail("nothing to save to"));
  none.edit({ A: "2" });
  assert.deepEqual([none.state, none.editable, none.values], ["none", false, {}]);
});

test("while the game is being started nothing is edited, and what was edited before is still saved", async () => {
  const { settings, saves, updates } = open();
  settings.edit({ A: "2" });
  settings.lock(true);
  settings.lock(true);
  assert.deepEqual(updates, [["user", "A"], ["status"]]);
  settings.edit({ B: "2" });
  assert.deepEqual([settings.editable, settings.state, settings.values], [false, "ready", { A: "2", B: "1" }]);
  const flushed = settings.flush();
  saves[0].done();
  assert.equal(await flushed, true);
  assert.deepEqual(saves[0].changes, { A: "2" });
  settings.lock(false);
  settings.edit({ B: "2" });
  assert.deepEqual([settings.editable, settings.values.B], [true, "2"]);
});

test("a file that can be read again can be edited again, although nothing in it has changed", () => {
  const { settings, updates, snapshot } = open();
  settings.receive(snapshot("unreadable"));
  settings.edit({ A: "2" });
  assert.deepEqual([settings.editable, settings.values.A], [false, "1"]);
  settings.receive(snapshot());
  settings.edit({ A: "2" });
  assert.deepEqual([settings.editable, settings.values.A], [true, "2"]);
  assert.deepEqual(updates, [["status"], ["status"], ["user", "A"]]);
});

test("the first look at a file that was locked at the start is no change from outside", () => {
  const open = (state, values) => {
    const settings = new Settings({ serial: 1, state, values }, () => assert.fail("nothing to save"));
    const updates = [];
    settings.subscribe(({ keys, from }) => updates.push([from, ...keys]));
    return { settings, updates };
  };
  // Until it is read the window has the defaults.
  const { settings, updates } = open("unreadable", { A: "default", B: "1" });
  settings.receive({ serial: 2, state: "unreadable", values: { A: "default", B: "1" } });
  settings.receive({ serial: 3, state: "ready", values: { A: "own", B: "1" } });
  assert.deepEqual(updates, [["status"], ["launcher", "A"]]);
  settings.receive({ serial: 4, state: "ready", values: { A: "other", B: "1" } });
  assert.deepEqual(updates.at(-1), ["outside", "A"]);
  // Read before, then locked: what it has afterwards somebody else has changed.
  const later = open("ready", { A: "own" });
  later.settings.receive({ serial: 2, state: "unreadable", values: { A: "own" } });
  later.settings.receive({ serial: 3, state: "ready", values: { A: "other" } });
  assert.deepEqual(later.updates, [["status"], ["outside", "A"]]);
});

test("a switch the player does not allow goes back alone: an edit of the same pause is saved", async () => {
  const { settings, saves, updates, file } = open({ A: "1", Extra: "JAXE_VSYNC=1" });
  settings.edit({ Extra: "JAXE_VSYNC=1;JAXE_LOG=D:\\log" });
  settings.edit({ A: "2" });
  const flushed = settings.saved();
  assert.deepEqual(saves[0].changes, { A: "2" }, "not held up by the question");
  saves[0].done();
  await tick();
  assert.deepEqual(saves[1].changes, { Extra: "JAXE_VSYNC=1;JAXE_LOG=D:\\log" });
  saves[1].reject("refused");
  assert.equal(await flushed, false, "the file does not have all that was edited");
  assert.equal(await settings.flush(), true, "and nothing is left that closing the window would lose");
  assert.deepEqual([settings.values, file, settings.error], [{ A: "2", Extra: "JAXE_VSYNC=1" }, { A: "2", Extra: "JAXE_VSYNC=1" }, "refused"]);
  assert.deepEqual(updates.at(-1), ["status", "Extra"]);
  assert.equal(await settings.saved(), true, "nothing is left to save");
});

test("switches that are allowed are saved after the other edits, and alone when there are no others", async () => {
  const { settings, saves, file } = open({ A: "1", Extra: "" });
  settings.edit({ Extra: "JAXE_HDR=1" });
  let flushed = settings.flush();
  assert.deepEqual(saves[0].changes, { Extra: "JAXE_HDR=1" });
  saves[0].done();
  assert.equal(await flushed, true);
  settings.edit({ Extra: "JAXE_HDR=0", A: "2" });
  flushed = settings.flush();
  saves[1].done();
  await tick();
  saves[2].done();
  assert.equal(await flushed, true);
  assert.deepEqual([saves.length, file], [3, { A: "2", Extra: "JAXE_HDR=0" }]);
});

test("an edit made while a save is being refused is not dropped with it", async () => {
  const { settings, saves, file } = open();
  settings.edit({ A: "bad" });
  const flushed = settings.saved();
  settings.edit({ B: "2" });
  saves[0].reject("refused");
  await tick();
  assert.deepEqual([settings.values, saves[1].changes], [{ A: "1", B: "2" }, { B: "2" }]);
  saves[1].done();
  assert.equal(await flushed, false);
  assert.deepEqual(file, { A: "1", B: "2" });
});

test("a file that is gone takes every edit with it", async () => {
  const { settings, saves } = open({ A: "1", Extra: "" });
  settings.edit({ A: "2", Extra: "JAXE_HDR=1" });
  const flushed = settings.saved();
  saves[0].reject("missing");
  assert.equal(await flushed, false);
  assert.equal(await settings.flush(), true);
  assert.deepEqual([settings.values, settings.state, saves.length], [{ A: "1", Extra: "" }, "missing", 1]);
});
