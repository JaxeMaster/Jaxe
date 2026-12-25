import assert from "node:assert/strict";
import { mock, test } from "node:test";
import "./dom.mjs";

const { dragSign, followDrags } = await import("../src/areas/addons/drag.ts");
const { FactStore } = await import("../src/state/facts.ts");

test("the sign says what a drop does, and why it does nothing", () => {
  const says = { mod: "Drop it", several: "One file at a time", other: "cannot be added", busy: "Not right now" };
  for (const [what, text] of Object.entries(says)) assert.ok(dragSign({ what, dropped: false }).text.includes(text), what);
});

test("the sign is there while a file is over the window, and a drop that did nothing keeps it for a moment", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  let now = 0;
  let listener;
  mock.method(performance, "now", () => now);
  globalThis.addEventListener = (_, listen) => (listener = listen);
  const move = (movementX) => listener({ movementX, movementY: 0 });
  // The one popover on the page.
  const sign = { open: false };
  document.body = {
    append: (element) => {
      sign.element = element;
      element.matches = () => sign.open;
      element.showPopover = () => (sign.open = true);
      element.hidePopover = () => (sign.open = false);
      element.remove = () => (sign.open = false);
    },
  };
  try {
    const facts = new FactStore({ drag: { what: "other", dropped: true } });
    const stop = new AbortController();
    followDrags({ facts }, stop.signal);
    facts.receive("hardware", {});
    assert.equal(sign.open, false, "an old drop is not told again");

    facts.receive("drag", { what: "mod", dropped: false });
    assert.equal(sign.open, true);
    mock.timers.tick(60_000);
    assert.equal(sign.open, true, "it stays as long as the file does");
    facts.receive("drag", null);
    assert.equal(sign.open, false);

    facts.receive("drag", { what: "several", dropped: false });
    facts.receive("drag", { what: "several", dropped: true });
    mock.timers.tick(3000);
    assert.equal(sign.open, true);
    assert.ok(sign.element.text.includes("One file at a time"));
    // The next file takes its place, and the old time does not end it.
    facts.receive("drag", { what: "mod", dropped: false });
    mock.timers.tick(3000);
    assert.equal(sign.open, true);
    facts.receive("drag", { what: "other", dropped: true });
    mock.timers.tick(3400);
    assert.equal(sign.open, false);

    // The program the file came from is gone: no more news, but the mouse is back.
    facts.receive("drag", { what: "mod", dropped: false });
    move(4);
    assert.equal(sign.open, true, "a move from just before the drag");
    now += 600;
    move(0);
    assert.equal(sign.open, true, "the mouse did not move");
    move(4);
    assert.equal(sign.open, false);
    facts.receive("drag", { what: "mod", dropped: false });
    assert.equal(sign.open, true, "the next drag has its sign");
    facts.receive("drag", { what: "other", dropped: true });
    now += 600;
    move(4);
    assert.equal(sign.open, true, "a refused drop still says why");

    stop.abort();
    facts.receive("drag", { what: "mod", dropped: false });
    assert.equal(sign.open, false);
  } finally {
    mock.timers.reset();
    mock.restoreAll();
    delete globalThis.addEventListener;
    delete document.body;
  }
});
