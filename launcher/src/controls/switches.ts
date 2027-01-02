import { h } from "../dom.ts";
import { t } from "../state/i18n.ts";
import { newPlaces, savedSwitches } from "../state/values.ts";
import { button } from "./button.ts";
import type { Control, ControlOptions } from "./types.ts";

// An unfinished name or a single letter after '=' can still become a drive path.
// Leave it in the box until the next character, Enter, F5 or blur. Otherwise a
// pause before ':' can save the letter even if the player refuses the path.
function unfinished(saved: string, typed: string): boolean {
  const known = saved.split(";").map((entry) => entry.trim());
  return typed.split(";").some((entry) => {
    entry = entry.trim();
    if (!entry || known.includes(entry)) return false;
    const at = entry.indexOf("=");
    return at < 0 || /^[a-z]?$/i.test(entry.slice(at + 1).trim());
  });
}

/** The box for Advanced switches, with the button that opens their reference. */
export function switchesBox({ labelledBy, describedBy, pick }: ControlOptions, openGuide: () => void): Control {
  // Files and folders are saved once they are complete: Rust asks about them, and not at every letter.
  let waiting = false;
  const commit = () => {
    if (!waiting) return;
    waiting = false;
    pick(savedSwitches(input.value));
  };
  let saved = "";
  const input = h("input", {
    class: "text mono",
    attrs: { type: "text", spellcheck: "false", autocomplete: "off", placeholder: "KEY=value;KEY=value", "aria-labelledby": labelledBy, "aria-describedby": describedBy },
    oninput: () => {
      waiting = newPlaces(saved, input.value).length > 0 || unfinished(saved, input.value);
      if (!waiting) pick(savedSwitches(input.value));
    },
    onblur: () => {
      commit();
      // No longer being typed: the box shows what is saved, without the `;` and the entries a save leaves out. When
      // only the window lost the focus, the player comes back to the box and types on.
      if (document.activeElement !== input) input.value = saved;
    },
    onkeydown: ({ key }) => ["Enter", "F5"].includes(key) && commit(),
  });
  return {
    element: h("div", { class: "switches-row" }, input, button({ glyph: "E8FD", label: t("btn.switches"), class: "square", click: openGuide })),
    // What is being typed stays as it is, also where a save writes it differently: a `;` or a space at the end, an
    // entry that is still empty. Only another value replaces it.
    show: (value) => {
      saved = value;
      if (waiting) return;
      if (savedSwitches(input.value) !== value) input.value = value;
    },
    enable: (on) => (input.disabled = !on),
    focus: () => input.focus(),
  };
}
