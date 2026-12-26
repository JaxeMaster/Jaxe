// The question for a key: press it, or pick it from a list.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { combo } from "../../controls/combo.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h, newId } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { actionRow, note } from "../../pages/parts.ts";
import { t } from "../../state/i18n.ts";
import { allKeys, keyOf, keyText, mouseKey, wheelKey } from "./keys.ts";
import { actionName, fits, MOST_KEYS, overlaps, reserved, sharedWith, takes, withKey, type Keys } from "./rules.ts";

const modifiers = new Set(["Shift", "Ctrl", "Alt"]);

/**
 * Asks for a key for `action`, instead of `old` or beside the ones it has. Resolves with what changes, undefined when
 * nothing does.
 */
export function askKey(app: App, action: string, old: string | undefined): Promise<Record<string, string[]> | undefined> {
  const known = () => app.facts.known.controls;
  const keys = (): Keys => known()?.keys ?? {};
  const read = (key: string) => keyText(key, { ...known()?.printed, ...seen });
  /** What was on keys without a name when they were pressed. */
  const seen: Record<string, string> = {};
  const stop = new AbortController();
  let done: Record<string, string[]> | undefined;
  /** Shift, Ctrl or Alt goes down first in Shift+Tab: it counts once it is let go alone. */
  let held: string | undefined;

  const [title, how, label] = [newId("press"), newId("press-how"), newId("press-list")];
  const kind = takes(action);
  const words = h("span", { attrs: { id: title } }, t({ all: "controls.press", buttons: "controls.pressNoWheel", keys: "controls.pressKeys" }[kind]));
  const box = h("div", { class: "press-box", attrs: { tabindex: 0, role: "button", autofocus: true, "aria-labelledby": title, "aria-describedby": how } }, icon("E765", 26), words);
  const answer = h("div", { class: "press-answer", attrs: { role: "status" } });
  const options = allKeys.filter((key) => fits(action, key));
  const texts = new Map(options.map((key) => [read(key), key]));
  const none = t("controls.pick");
  const names = [none, ...texts.keys()];
  const list = combo({ key: "", choices: names, labelledBy: label, describedBy: how, deliberate: true, pick: (name) => name !== none && take(texts.get(name)!) });
  list.show(none, names);

  function save(key: string, from: readonly string[] = []): void {
    const now = keys();
    const own = withKey(now[action] ?? [], key, old);
    done = { [action]: own, ...Object.fromEntries(from.map((other) => [other, now[other]!.filter((one) => !overlaps(one, key))])) };
    stop.abort();
  }

  /** Says something about the pressed key and offers what to do. The first button has the focus. */
  function say(lines: readonly (string | false)[], ...buttons: HTMLElement[]): void {
    const text = lines.filter((line) => line !== false).map((line) => h("p", {}, line));
    answer.replaceChildren(note(h("div", {}, ...text), "warn"), actionRow(...buttons));
    buttons[0]?.focus();
  }

  const again = () => button({ text: t("controls.other"), look: "ghost", click: () => (answer.replaceChildren(), list.show(none, names), box.focus()) });

  function take(key: string | undefined): void {
    answer.replaceChildren();
    if (!key) return say([t("controls.unknownKey")]);
    if (key === old) return stop.abort();
    if (!fits(action, key)) return say([t("controls.unfit", read(key))]);
    const own = keys()[action] ?? [];
    if (own.some((one) => one !== old && overlaps(one, key))) return say([t("controls.already", read(key))]);
    if (old === undefined && own.length >= MOST_KEYS) return say([t("controls.full", MOST_KEYS)]);
    const others = sharedWith(keys(), action, key);
    const isReserved = reserved.includes(key);
    if (!others.length && !isReserved) return save(key);
    const lines = [
      others.length > 0 && t("controls.taken", read(key), others.map(actionName).join(", ")),
      others.length > 0 && t("controls.takenAbout"),
      isReserved && t("controls.reserved", read(key), t(`controls.reserved.${key}`)),
    ];
    if (!others.length) return say(lines, button({ text: t("controls.useAnyway"), click: () => save(key) }), again());
    say(lines, button({ text: t("controls.move"), look: "accent", click: () => save(key, others) }), button({ text: t("controls.both"), click: () => save(key) }), again());
  }

  const own = (event: Event) => {
    event.preventDefault();
    event.stopPropagation();
  };
  box.addEventListener("keydown", (event) => {
    // The gamepad's keys are no real ones, and Esc stays the way out.
    if (!event.isTrusted || event.key === "Escape") return;
    if (event.key === "Tab" && event.shiftKey) return void (held = undefined);
    own(event);
    if (event.repeat) return;
    const key = keyOf(event);
    held = key && modifiers.has(key) ? key : undefined;
    if (held) return;
    if (key && (key.startsWith("0x") || key.includes(":")) && event.key.length === 1 && event.key.trim()) seen[key] = event.key.toLocaleUpperCase();
    take(key);
  });
  box.addEventListener("keyup", (event) => {
    if (!event.isTrusted || !held || keyOf(event) !== held) return;
    own(event);
    const key = held;
    held = undefined;
    take(key);
  });
  box.addEventListener("pointerdown", (event) => {
    own(event);
    box.focus();
    take(mouseKey(event.button));
  });
  // The buttons at the side of a mouse go back and forward otherwise.
  for (const name of ["mousedown", "mouseup", "auxclick", "contextmenu"] as const) box.addEventListener(name, own);
  box.addEventListener(
    "wheel",
    (event) => {
      own(event);
      take(wheelKey(event.deltaY));
    },
    { passive: false },
  );

  const body = h(
    "div",
    { class: "press" },
    box,
    answer,
    h("div", { class: "press-list" }, h("span", { attrs: { id: label } }, t("controls.fromList")), list.element),
    h("p", { class: "press-how", attrs: { id: how } }, t("controls.pressHow")),
  );
  const buttons = [{ text: t("ui.btn.Cancel") }];
  return openDialog({ title: t("controls.pressTitle", actionName(action)), width: 520, body, buttons, signal: stop.signal }).then(() => done);
}
