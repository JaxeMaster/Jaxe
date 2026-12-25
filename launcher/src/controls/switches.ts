import { h } from "../dom.ts";
import { t } from "../state/i18n.ts";
import { newPlaces } from "../state/values.ts";
import { button } from "./button.ts";
import type { Control, ControlOptions } from "./types.ts";

/** The box for Advanced switches, with the button that opens their reference. */
export function switchesBox({ labelledBy, describedBy, pick }: ControlOptions, openGuide: () => void): Control {
  // Files and folders are saved once they are complete: Rust asks about them, and not at every letter.
  let waiting = false;
  const commit = () => {
    if (!waiting) return;
    waiting = false;
    pick(input.value.trim());
  };
  let saved = "";
  const input = h("input", {
    class: "text mono",
    attrs: { type: "text", spellcheck: "false", autocomplete: "off", placeholder: "KEY=value;KEY=value", "aria-labelledby": labelledBy, "aria-describedby": describedBy },
    oninput: () => {
      waiting = newPlaces(saved, input.value).length > 0;
      if (!waiting) pick(input.value.trim());
    },
    onblur: commit,
    onkeydown: ({ key }) => ["Enter", "F5"].includes(key) && commit(),
  });
  return {
    element: h("div", { class: "switches-row" }, input, button({ glyph: "E8FD", label: t("btn.switches"), class: "square", click: openGuide })),
    // What is being typed stays as it is, a space at the end included.
    show: (value) => {
      saved = value;
      if (waiting) return;
      if (input.value.trim() !== value) input.value = value;
    },
    enable: (on) => (input.disabled = !on),
    focus: () => input.focus(),
  };
}
