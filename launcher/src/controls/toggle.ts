import { h, setAttributes } from "../dom.ts";
import { choiceText } from "../state/i18n.ts";
import type { Control, ControlOptions } from "./types.ts";

export function toggle({ key, labelledBy, describedBy, pick }: ControlOptions): Control {
  const text = h("span", { class: "toggle-text", attrs: { "aria-hidden": "true" } });
  const isOn = () => element.getAttribute("aria-checked") === "true";
  const set = (on: boolean) => on !== isOn() && pick(on ? "On" : "Off");
  const element = h(
    "button",
    {
      class: "toggle",
      attrs: { type: "button", role: "switch", "aria-labelledby": labelledBy, "aria-describedby": describedBy },
      onclick: () => set(!isOn()),
      onkeydown: (event) => {
        if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
        event.preventDefault();
        set(event.key === "ArrowRight");
      },
    },
    text,
    h("span", { class: "toggle-track" }, h("span", { class: "toggle-knob" })),
  );
  return {
    element,
    show: (value) => {
      setAttributes(element, { "aria-checked": value === "On" ? "true" : "false" });
      text.textContent = choiceText(key, value);
    },
    enable: (on) => (element.disabled = !on),
    focus: () => element.focus(),
  };
}
