// The launcher by gamepad. D-pad or left stick: up and down go from control to control, left and right change the value.
// A presses, opens a list and picks from it; B goes back. LB and RB turn the pages, Start is Play, the right stick
// scrolls. Only while the window is in front and no game runs, so that the game's own use never reaches the launcher.
import type { App } from "../../app.ts";
import { rows } from "../../state/schema.ts";
import { baseOf } from "../../state/rules.ts";
import { changesFor } from "../../state/values.ts";
import { beside, held, Presses, type Direction, type Key } from "./pad.ts";

const TICK = 40;
/** On the root element while the gamepad is used: style.css then shows the focus always. */
const USED = "data-play-pad";

const focused = () => document.activeElement as HTMLElement | null;
const openDialog = () => [...document.querySelectorAll<HTMLDialogElement>("dialog[open]")].at(-1);

/** A key as if typed. Whether something acted on it. */
function type(key: string, target: EventTarget | null = focused(), more: KeyboardEventInit = {}): boolean {
  return !(target ?? document).dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more }));
}

/** What Tab stops at, in its order. */
function stops(): HTMLElement[] {
  const all = (openDialog() ?? document).querySelectorAll<HTMLElement>("button, input, summary, [tabindex]");
  return [...all].filter((element) => element.tabIndex >= 0 && !element.matches(":disabled") && element.checkVisibility({ visibilityProperty: true }));
}

/** The first stop of the page or the dialog. */
const enter = (list = stops()) => (list.find((element) => element.closest("main, dialog")) ?? list[0])?.focus();

/** The next stop, around the end. From nowhere the first one of the page. */
function step(by: 1 | -1): void {
  const list = stops();
  const from = focused();
  if (!list.length) return;
  if (!from || from === document.body) return enter(list);
  // The focus can be on something Tab skips, or that was switched off meanwhile.
  const after = list.findIndex((element) => element === from || from.compareDocumentPosition(element) & Node.DOCUMENT_POSITION_FOLLOWING);
  const at = after < 0 ? list.length : after;
  const next = by < 0 ? at - 1 : list[at] === from ? at + 1 : at;
  list[(next + list.length) % list.length]!.focus();
}

function slide(slider: HTMLInputElement, by: 1 | -1): void {
  if (by > 0) slider.stepUp();
  else slider.stepDown();
  slider.dispatchEvent(new Event("input", { bubbles: true }));
}

function sideways(direction: "left" | "right"): void {
  const from = focused();
  if (from instanceof HTMLInputElement && from.type === "range") return slide(from, direction === "right" ? 1 : -1);
  if (type(direction === "left" ? "ArrowLeft" : "ArrowRight") || !from) return;
  // After LB or RB: from the page's name into the page.
  if (direction === "right" && from.closest("nav")) return enter();
  const others = stops();
  const next = beside(from.getBoundingClientRect(), others.map((element) => element.getBoundingClientRect()), direction);
  if (next !== undefined) others[next]!.focus();
}

/** Send-PadDir. */
function move(direction: Direction): void {
  const list = focused()?.getAttribute("role") === "combobox";
  const back = direction === "up" || direction === "left";
  const vertical = direction === "up" || direction === "down";
  // An open list takes every direction; a closed one changes its value with left and right.
  if (list && (!vertical || focused()?.getAttribute("aria-expanded") === "true")) type(back ? "ArrowUp" : "ArrowDown");
  else if (vertical) step(back ? -1 : 1);
  else sideways(direction);
}

function press(app: App): void {
  const element = focused();
  if (element instanceof HTMLInputElement && element.type === "range") {
    const row = rows.get(element.closest<HTMLElement>("[data-key]")?.dataset.key ?? "")?.row;
    if (row) app.edit(changesFor(row, baseOf(row, app.world())));
  } else if (element?.matches("button:not([role=combobox]), input[type=checkbox], summary")) element.click();
  else type("Enter");
}

function back(): void {
  // The browser closes a dialog only for a real key.
  if (!type("Escape")) openDialog()?.close();
}

function act(app: App, key: Key): void {
  if (key === "press") return press(app);
  if (key === "back") return back();
  if (key === "previous" || key === "next") {
    if (openDialog()) return;
    type("Tab", document, { ctrlKey: true, shiftKey: key === "previous" });
    return document.querySelector<HTMLElement>(".nav-item[aria-current]")?.focus();
  }
  if (key === "start") return void (openDialog() || type("F5", document));
  move(key);
}

export function startGamepad(app: App, signal: AbortSignal): void {
  const presses = new Presses();
  const root = document.documentElement;
  let timer: ReturnType<typeof setInterval> | undefined;
  const stop = () => {
    clearInterval(timer);
    timer = undefined;
  };
  const tick = () => {
    const now = held(navigator.getGamepads());
    if (!now) return stop();
    const front = document.hasFocus() && !app.facts.known.game?.running;
    const keys = presses.next(now.keys, performance.now(), front);
    if (keys.length) root.setAttribute(USED, "");
    for (const key of keys) act(app, key);
    if (front && now.scroll && !openDialog()) document.querySelector("main")?.scrollBy(0, now.scroll);
  };
  const begin = () => (timer ??= setInterval(tick, TICK));
  const other = (event: Event) => event.isTrusted && root.removeAttribute(USED);

  addEventListener("gamepadconnected", begin, { signal });
  addEventListener("pointerdown", other, { signal, capture: true });
  addEventListener("keydown", other, { signal, capture: true });
  // The window was built again for another language: a gamepad that was there says nothing.
  begin();
  signal.addEventListener("abort", stop);
}
