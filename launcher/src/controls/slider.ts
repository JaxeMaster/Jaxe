import { h } from "../dom.ts";
import { choiceText, t } from "../state/i18n.ts";
import { choiceWith } from "../state/profile.ts";
import { slide } from "../state/slide.ts";
import { button } from "./button.ts";
import type { Control, ControlOptions } from "./types.ts";

/**
 * A slider over the row's choices, with the picked one written beside it. Where "Profile" is one of them it is not on the
 * track but a button in front of it.
 */
export function slider({ key, choices, labelledBy, describedBy, pick }: ControlOptions): Control {
  const now = slide(key, choices);
  const text = h("output", { class: "slider-value" });
  const input = h("input", {
    class: "slider",
    attrs: { type: "range", min: 0, max: now.steps.length - 1, step: 1, "aria-labelledby": labelledBy, "aria-describedby": describedBy },
    // Before the thumb moves: a click where it already is takes the value off the profile too.
    onpointerdown: ({ button: pressed }) => {
      const value = pressed === 0 && !input.disabled ? now.touched() : undefined;
      if (value !== undefined) pick(value);
    },
    oninput: () => pick(now.steps[input.valueAsNumber]!),
  });
  const profile = now.follows && button({ text: t("opt.Profile"), class: "slider-profile", click: () => pick(now.toggled()) });
  const element = h("div", { class: "slider-row" }, profile, input, text);
  return {
    element,
    show: (value, _, stands) => {
      now.show(value, stands?.value);
      const follows = value === "Profile";
      element.classList.toggle("follows", follows);
      if (profile) profile.setAttribute("aria-pressed", String(follows));
      input.valueAsNumber = now.at();
      input.style.setProperty("--part", String(now.at() / Math.max(1, now.steps.length - 1)));
      text.textContent = (follows && stands?.text) || choiceText(key, value);
      input.setAttribute("aria-valuetext", follows ? (stands ? choiceWith(key, value, stands) : t("opt.Profile")) : text.textContent);
    },
    enable: (on) => {
      input.disabled = !on;
      if (profile) profile.disabled = !on;
    },
    focus: () => input.focus(),
  };
}
