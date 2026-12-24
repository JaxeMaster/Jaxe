import { h } from "../dom.ts";
import { t } from "../state/i18n.ts";
import { button } from "./button.ts";
import type { Control, ControlOptions } from "./types.ts";

/** The box for Advanced switches, with the button that opens their reference. */
export function switchesBox({ labelledBy, describedBy, pick }: ControlOptions, openGuide: () => void): Control {
  const input = h("input", {
    class: "text mono",
    attrs: { type: "text", spellcheck: "false", autocomplete: "off", placeholder: "KEY=value;KEY=value", "aria-labelledby": labelledBy, "aria-describedby": describedBy },
    oninput: () => pick(input.value.trim()),
  });
  return {
    element: h("div", { class: "switches-row" }, input, button({ glyph: "E8FD", label: t("btn.switches"), class: "square", click: openGuide })),
    // What is being typed stays as it is, a space at the end included.
    show: (value) => {
      if (input.value.trim() !== value) input.value = value;
    },
    enable: (on) => (input.disabled = !on),
    focus: () => input.focus(),
  };
}
