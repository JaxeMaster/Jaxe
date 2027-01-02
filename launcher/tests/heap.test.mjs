import "./dom.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";

globalThis.window = new EventTarget();
const { heapCard } = await import("../src/areas/fixes/heap.ts");
const { heaps } = await import("../src/areas/fixes/preview.ts");
const { heapChip } = await import("../src/areas/hardware/card.ts");

/** The card with this state, and what it asked of the backend. */
function card(heap, editable = true) {
  const did = [];
  const app = {
    facts: { known: heap ? { shaderHeap: heap } : {} },
    settings: { editable },
    run: (name, input) => void did.push([name, input]),
    job: async (name, input) => void did.push([name, input]),
  };
  const view = heapCard(app);
  view.sync();
  const buttons = () => view.element.all((e) => e.tag === "button" && !e.hidden);
  const press = (button) => button.dispatchEvent(new Event("click"));
  const shown = (next) => ((app.facts.known = next ? { shaderHeap: next } : {}), view.sync());
  return { view, did, buttons, press, shown };
}

test("without an NVIDIA card or an engine that can read the heap, the card is not there", () => {
  const { view, shown } = card(undefined);
  assert.equal(view.element.hidden, true);
  assert.equal(view.element.text, "");
  shown(heaps.notSet);
  assert.equal(view.element.hidden, false);
  shown(null);
  assert.equal(view.element.hidden, true);
});

test("each state of the shader heap has its words and only the buttons that do something", () => {
  const { view, buttons, shown } = card(heaps.notSet);
  const texts = () => buttons().map((button) => button.text);
  assert.match(view.element.text, /^NVIDIA shader heap.*512 MiB.*2048 MiB\.Not set \(512 MiB\)Set to 2048 MiB$/);
  assert.deepEqual(texts(), ["Set to 2048 MiB"]);
  shown(heaps.set);
  assert.match(view.element.text, /Set to 2048 MiBRemove$/);
  assert.deepEqual(texts(), ["Remove"]);
  shown(heaps.low);
  assert.deepEqual(texts(), ["Remove", "Set to 2048 MiB"]);
  shown(heaps.foreign);
  assert.deepEqual(texts(), []);
  assert.match(view.element.text, /a driver profile that Jaxe did not make.*Set to 1024 MiB$/);
  shown(heaps.unknown);
  assert.deepEqual(texts(), ["Check again"]);
  assert.match(view.element.text, /could not be read, so nothing is offered\.Unknown/);
});

test("the buttons ask the backend for a job that asks the player, and nothing else", () => {
  const { did, buttons, press, shown } = card(heaps.notSet);
  assert.deepEqual(did, [], "showing the card asks for nothing");
  press(buttons()[0]);
  shown(heaps.set);
  press(buttons()[0]);
  shown(heaps.unknown);
  press(buttons()[0]);
  assert.deepEqual(did, [
    ["fixes.heap", { act: "set" }],
    ["fixes.heap", { act: "remove" }],
    ["fixes.heapCheck", undefined],
  ]);
});

test("while the game runs or starts, the heap cannot be changed", () => {
  const { buttons } = card(heaps.low, false);
  assert.deepEqual(buttons().map((button) => button.disabled), [true, true]);
  assert.deepEqual(card(heaps.low).buttons().map((button) => button.disabled), [false, false]);
});

test("the hardware card names the heap when it is known, accented while the Fixes page offers to set it", () => {
  const chip = (heap) => heapChip(heap).map((element) => [element.text, element.className, element.dataset.tip]);
  assert.deepEqual(chip(undefined), []);
  assert.deepEqual(chip(heaps.unknown), []);
  assert.deepEqual(chip(heaps.notSet), [["Shader heap: Not set (512 MiB)", "chip accent", "Fixes → NVIDIA shader heap"]]);
  assert.deepEqual(chip(heaps.set), [["Shader heap: Set to 2048 MiB", "chip plain", "Fixes → NVIDIA shader heap"]]);
  assert.deepEqual(chip(heaps.foreign), [["Shader heap: Set to 1024 MiB", "chip plain", "Fixes → NVIDIA shader heap"]]);
});
