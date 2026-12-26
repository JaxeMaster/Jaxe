import assert from "node:assert/strict";
import test from "node:test";
import { Jobs } from "../src/state/jobs.ts";

const text = { key: "app.working", args: [] };

test("messages that come before the window listens are heard once", () => {
  const jobs = new Jobs();
  const early = [
    { type: "started", id: 1, name: "a.b" },
    { type: "toast", glyph: "E73E", text },
    { type: "ended", id: 1, name: "a.b", outcome: "failed", lines: [text], text: null },
  ];
  early.forEach((news) => jobs.receive(news));
  const heard = [];
  jobs.subscribe((news) => heard.push(news));
  assert.deepEqual(jobs.unheard(), early.slice(1));
  assert.deepEqual(jobs.unheard(), []);
  jobs.receive(early[1]);
  assert.deepEqual(heard, [early[1]]);
  assert.deepEqual(jobs.unheard(), []);
});

test("an answered question is not asked again, a newer one is", async () => {
  const jobs = new Jobs();
  const ask = (number) => jobs.receive({ type: "question", id: 1, number, question: { kind: "info", lines: [text], buttons: [text] } });
  jobs.receive({ type: "started", id: 1, name: "a.b" });
  ask(1);
  jobs.answered(1);
  assert.equal(jobs.now.question, undefined);
  ask(2);
  jobs.answered(1);
  assert.equal(jobs.now.question.number, 2);
  const end = jobs.end(1);
  jobs.receive({ type: "ended", id: 1, name: "a.b", outcome: "cancelled", lines: [], text: null });
  assert.equal(await end, false);
  assert.equal(await jobs.end(1), false);
});
