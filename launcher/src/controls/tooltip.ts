// One tooltip for the whole window, for every element with a data-tip. It follows the pointer or the keyboard focus.
import { h } from "../dom.ts";
import { place } from "./place.ts";

const WAIT = 450;

/**
 * Gives an element a tooltip. Screen readers get it as a description unless it only repeats the name. `beside` puts it
 * to the right when it shows for the keyboard focus, for entries that have others below them.
 */
export function setTip(element: HTMLElement, text: string | undefined, beside = false): void {
  element.toggleAttribute("data-tip-beside", beside);
  if (!text) {
    delete element.dataset.tip;
    element.removeAttribute("aria-description");
    return;
  }
  element.dataset.tip = text;
  const name = element.getAttribute("aria-label") ?? element.textContent;
  if (name !== text) element.setAttribute("aria-description", text);
}

let watch: ((root: ShadowRoot) => void) | undefined;

/** Shows those of a shadow tree too. The document does not hear of what moves within one. */
export const tipsIn = (root: ShadowRoot): void => watch?.(root);

export function startTooltips(signal: AbortSignal): void {
  const tip = h("div", { class: "tooltip", attrs: { popover: "manual", "aria-hidden": "true" } });
  document.body.append(tip);
  let owner: HTMLElement | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const hide = () => {
    clearTimeout(timer);
    owner = undefined;
    if (tip.matches(":popover-open")) tip.hidePopover();
  };
  const open = (target: HTMLElement, at?: { x: number; y: number }) => {
    if (!target.isConnected || !target.dataset.tip) return hide();
    tip.textContent = target.dataset.tip;
    tip.showPopover();
    const box = target.getBoundingClientRect();
    // Beside a sidebar on the right there is only room to the left.
    const left = box.left > innerWidth / 2 ? box.left - 8 - tip.getBoundingClientRect().width : box.right + 8;
    const anchor = "tipBeside" in target.dataset ? { left, top: box.top, bottom: box.top - 6 } : box;
    place(tip, at ? { left: at.x, top: at.y, bottom: at.y + 14 } : anchor, 6);
  };
  const enter = (event: Event, at?: () => { x: number; y: number }) => {
    // Outside a shadow tree the event only names the tree.
    const [inner] = event.composedPath();
    const target = inner instanceof Element ? inner.closest<HTMLElement>("[data-tip]") : null;
    if (target === owner) return;
    hide();
    if (!target) return;
    owner = target;
    timer = setTimeout(() => open(target, at?.()), WAIT);
  };

  let pointer = { x: 0, y: 0 };
  const options = { signal, passive: true };
  document.addEventListener("pointermove", (event) => (pointer = { x: event.clientX, y: event.clientY }), options);
  document.addEventListener("pointerover", (event) => event.pointerType !== "touch" && enter(event, () => pointer), options);
  document.addEventListener("focusin", (event) => (event.composedPath()[0] as Element).matches(":focus-visible") && enter(event), options);
  document.addEventListener("focusout", hide, options);
  watch = (root) => {
    root.addEventListener("pointerover", (event) => (event as PointerEvent).pointerType !== "touch" && enter(event, () => pointer), options);
    root.addEventListener("focusin", (event) => (event.target as Element).matches(":focus-visible") && enter(event), options);
    root.addEventListener("focusout", hide, options);
  };
  document.addEventListener("pointerdown", hide, options);
  document.addEventListener("scroll", hide, { ...options, capture: true });
  document.addEventListener("keydown", (event) => event.key === "Escape" && hide(), options);
  document.documentElement.addEventListener("pointerleave", hide, options);
  signal.addEventListener("abort", () => tip.remove());
}
