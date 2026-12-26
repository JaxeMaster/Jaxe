// One choice of several shown side by side: the segmented control and the theme swatches. One tab stop; the arrow keys
// pick, as in a group of radio buttons.
import { arrowTarget, h, setAttributes } from "../dom.ts";
import { choiceText } from "../state/i18n.ts";
import { themeOf } from "../theme/theme.ts";
import { setTip } from "./tooltip.ts";
import type { Control, ControlOptions } from "./types.ts";

function group(name: string, { choices, labelledBy, describedBy, pick }: ControlOptions, content: (choice: string, item: HTMLElement) => void) {
  const items = choices.map((choice) => {
    const item = h("button", { class: `${name}-item`, attrs: { type: "button", role: "radio" }, onclick: () => pick(choice) });
    item.dataset.value = choice;
    content(choice, item);
    return item;
  });
  const element = h(
    "div",
    {
      class: name,
      attrs: { role: "radiogroup", "aria-labelledby": labelledBy, "aria-describedby": describedBy },
      onkeydown: (event) => {
        const there = items.filter((item) => !item.hidden);
        const next = arrowTarget(event, there, "row") ?? arrowTarget(event, there, "column");
        if (!next) return;
        event.preventDefault();
        next.focus();
        if (next.getAttribute("aria-checked") !== "true") pick(next.dataset.value!);
      },
    },
    ...items,
  );
  const control: Control = {
    element,
    show: (value, offered) => {
      for (const item of items) {
        const on = item.dataset.value === value;
        item.hidden = !offered.includes(item.dataset.value!);
        setAttributes(item, { "aria-checked": on ? "true" : "false", tabindex: on ? 0 : -1 });
      }
    },
    enable: (on) => {
      for (const item of items) item.disabled = !on;
    },
    focus: () => items.find((item) => item.tabIndex === 0)?.focus(),
  };
  return control;
}

export function segmented(options: ControlOptions): Control {
  const control = group("seg", options, (choice, item) => item.append(choiceText(options.key, choice)));
  control.element.style.setProperty("--least", `${Math.min(380, Math.max(190, 96 * options.choices.length))}px`);
  return control;
}

export function swatches(options: ControlOptions): Control {
  const name = h("span", { class: "swatch-name", attrs: { "aria-hidden": "true" } });
  const control = group("swatches", options, (choice, item) => {
    const { colors } = themeOf(choice);
    const disc = h("span", { class: "swatch" }, h("span", { class: "swatch-dot" }));
    disc.style.setProperty("--fill", colors.Surface!);
    disc.style.setProperty("--edge", colors.Line2!);
    disc.style.setProperty("--dot", colors.Accent!);
    item.setAttribute("aria-label", choice);
    item.append(disc);
    setTip(item, choice);
  });
  return {
    ...control,
    element: h("div", { class: "swatch-row" }, name, control.element),
    show: (value, choices) => {
      control.show(value, choices);
      name.textContent = value;
    },
  };
}
