// A drop-down list that looks like the rest of the window, which a <select> does not. Keyboard as in the PowerShell
// launcher: up and down change the value while it is closed; Enter, Space, F4 or Alt with an arrow open it.
import { h, newId, pageScale, setAttributes } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { choiceText } from "../state/i18n.ts";
import { choiceWith, type Stands } from "../state/profile.ts";
import { place } from "./place.ts";
import type { Control, ControlOptions } from "./types.ts";

const TALLEST = 340;

export function combo({ key, choices: first, labelledBy, describedBy, deliberate, pick }: ControlOptions): Control {
  let choices = first;
  let value = first[0] ?? "";
  let stands: Stands | undefined;
  let marked = 0;
  let typed = "";
  let typing: ReturnType<typeof setTimeout> | undefined;
  let popup: HTMLElement | undefined;
  const text = h("span", { class: "combo-text", attrs: { id: newId("value") } });
  const listId = newId("list");

  const element = h(
    "button",
    {
      class: "combo",
      attrs: {
        type: "button",
        role: "combobox",
        "aria-haspopup": "listbox",
        "aria-expanded": "false",
        "aria-labelledby": `${labelledBy} ${text.id}`,
        "aria-describedby": describedBy,
      },
      onclick: () => (popup ? close() : open()),
      onkeydown: (event) => onKey(event),
      onblur: () => close(),
    },
    text,
    icon("E70D", 12),
  );

  const options = () => [...(popup?.children ?? [])] as HTMLElement[];

  /** Nothing is marked when the list opens with a value that is not in it: leaving it then changes nothing. */
  function mark(at: number, scroll = true): void {
    marked = Math.min(choices.length - 1, at);
    options().forEach((option, i) => option.classList.toggle("marked", i === marked));
    const option = options()[marked];
    if (!option) return;
    element.setAttribute("aria-activedescendant", option.id);
    if (scroll) option.scrollIntoView({ block: "nearest" });
  }

  function open(): void {
    popup = h("div", { class: "combo-list", attrs: { id: listId, role: "listbox", popover: "manual", "aria-labelledby": labelledBy } });
    // The button keeps the focus while the list is open.
    popup.addEventListener("pointerdown", (event) => event.preventDefault());
    choices.forEach((choice, i) => {
      const option = h(
        "div",
        {
          class: "combo-option",
          attrs: { id: `${listId}-${i}`, role: "option", "aria-selected": choice === value ? "true" : "false" },
          onpointermove: () => marked !== i && mark(i, false),
          onclick: () => choose(i),
        },
        choiceWith(key, choice, stands),
      );
      popup!.append(option);
    });
    // After the button, so a dialog above the page would not cover it.
    element.after(popup);
    const box = element.getBoundingClientRect();
    popup.style.minWidth = `${box.width / pageScale()}px`;
    popup.showPopover();
    place(popup, box, 4, TALLEST);
    setAttributes(element, { "aria-expanded": "true", "aria-controls": listId });
    mark(choices.indexOf(value));
    addEventListener("scroll", onScroll, { capture: true, passive: true });
    addEventListener("resize", close);
  }

  function close(): void {
    if (!popup) return;
    removeEventListener("scroll", onScroll, { capture: true });
    removeEventListener("resize", close);
    popup.remove();
    popup = undefined;
    setAttributes(element, { "aria-expanded": "false", "aria-controls": undefined, "aria-activedescendant": undefined });
  }

  // The list would stay behind when the page under it moves.
  function onScroll(event: Event): void {
    if (event.target !== popup) close();
  }

  function choose(at: number): void {
    close();
    const choice = choices[at];
    if (choice !== undefined && choice !== value) pick(choice);
  }

  function find(letter: string): void {
    clearTimeout(typing);
    typing = setTimeout(() => (typed = ""), 700);
    typed += letter.toLowerCase();
    if (deliberate && !popup) open();
    // The same letter again goes on to the next choice that starts with it.
    const repeated = [...typed].every((c) => c === typed[0]);
    const wanted = repeated ? typed[0]! : typed;
    const from = popup ? marked : choices.indexOf(value);
    const order = choices.map((_, i) => (choices.length + from + i + (repeated ? 1 : 0)) % choices.length);
    const hit = order.find((i) => choiceText(key, choices[i]!).replace(/^★\s*/, "").toLowerCase().startsWith(wanted));
    if (hit === undefined) return;
    if (popup) mark(hit);
    else choose(hit);
  }

  function onKey(event: KeyboardEvent): void {
    const { key: name } = event;
    if (event.ctrlKey || event.metaKey) return;
    const steps: Record<string, number> = { ArrowUp: -1, ArrowDown: 1, PageUp: -8, PageDown: 8, Home: -Infinity, End: Infinity };
    const from = popup ? marked : choices.indexOf(value);
    if (name === "F4" || (event.altKey && (name === "ArrowDown" || name === "ArrowUp"))) popup ? close() : open();
    else if (event.altKey) return;
    else if (name in steps) {
      const at = Math.max(0, Math.min(choices.length - 1, from + steps[name]!));
      if (deliberate && !popup) open();
      else if (popup) mark(at);
      else choose(at);
    } else if (name === "Enter" || (name === " " && !typed)) popup ? choose(marked) : open();
    else if (name === "Escape" && popup) close();
    else if (name === "Tab") {
      if (popup) choose(marked);
      return;
    } else if (name.length === 1) find(name);
    else return;
    event.preventDefault();
    event.stopPropagation();
  }

  return {
    element: h("div", { class: "combo-box" }, element),
    show: (next, list, profile) => {
      if (popup && (list !== choices || next !== value)) close();
      choices = list;
      value = next;
      stands = profile;
      text.textContent = choiceWith(key, next, stands);
    },
    enable: (on) => {
      if (!on) close();
      element.disabled = !on;
    },
    focus: () => element.focus(),
  };
}
