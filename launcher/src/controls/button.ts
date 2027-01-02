import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { setTip } from "./tooltip.ts";

export interface ButtonOptions {
  text?: string;
  glyph?: string;
  look?: "normal" | "ghost" | "accent";
  /** The name when there is no text. Also shown as a tooltip. */
  label?: string;
  tip?: string;
  class?: string;
  click(): void;
}

export function button({ text, glyph, look = "normal", label, tip, class: extra = "", click }: ButtonOptions): HTMLButtonElement {
  const element = h(
    "button",
    { class: `button ${look} ${extra}`.trim(), attrs: { type: "button", "aria-label": label }, onclick: click },
    glyph ? icon(glyph, 16) : null,
    text ? h("span", {}, text) : null,
  );
  if (tip ?? label) setTip(element, (tip ?? label)!);
  return element;
}
