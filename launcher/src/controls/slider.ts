import { h } from "../dom.ts";
import { choiceText } from "../state/i18n.ts";
import type { Control, ControlOptions } from "./types.ts";

/** A slider over the row's choices, with the picked one written beside it. */
export function slider({ key, choices, labelledBy, describedBy, pick }: ControlOptions): Control {
  const text = h("output", { class: "slider-value" });
  const input = h("input", {
    class: "slider",
    attrs: { type: "range", min: 0, max: choices.length - 1, step: 1, "aria-labelledby": labelledBy, "aria-describedby": describedBy },
    oninput: () => pick(choices[input.valueAsNumber]!),
  });
  return {
    element: h("div", { class: "slider-row" }, input, text),
    show: (value) => {
      const at = Math.max(0, choices.indexOf(value));
      input.valueAsNumber = at;
      input.style.setProperty("--part", String(at / Math.max(1, choices.length - 1)));
      text.textContent = choiceText(key, value);
      input.setAttribute("aria-valuetext", text.textContent);
    },
    enable: (on) => (input.disabled = !on),
    focus: () => input.focus(),
  };
}
