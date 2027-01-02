import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";

const STAYS = 3400;
const LEAVES = 220;

/** The short message at the bottom of the page, one at a time. Screen readers announce it. */
export function toaster() {
  const element = h("div", { class: "toast", attrs: { role: "status" } });
  let timer: ReturnType<typeof setTimeout> | undefined;
  const show = (text: string, glyph = "E73E") => {
    clearTimeout(timer);
    const box = h("div", { class: "toast-box" }, h("span", { class: "toast-icon" }, icon(glyph, 14)), h("span", {}, text));
    element.replaceChildren(box);
    timer = setTimeout(() => {
      box.classList.add("leaving");
      timer = setTimeout(() => element.replaceChildren(), LEAVES);
    }, STAYS);
  };
  return { element, show };
}
