// A button that opens a short list of things to do.
import { button } from "../../controls/button.ts";
import { place } from "../../controls/place.ts";
import { arrowTarget, h, newId } from "../../dom.ts";
import { icon } from "../../icons/index.ts";

export interface Entry {
  text: string;
  glyph: string;
  click(): void;
}

export interface Menu {
  element: HTMLElement;
  enable(on: boolean): void;
  /** What it is called where there are several. */
  name(label: string): void;
}

export function menu(text: string, entries: readonly Entry[]): Menu {
  const id = newId("menu");
  let popup: HTMLElement | undefined;

  const opener = button({ text, look: "ghost", click: () => (popup ? close(true) : open()) });
  opener.append(icon("E70D", 12));
  opener.setAttribute("aria-haspopup", "menu");
  opener.setAttribute("aria-expanded", "false");
  opener.addEventListener("keydown", (event) => {
    if (event.key !== "ArrowDown" || popup) return;
    event.preventDefault();
    open();
  });

  function open(): void {
    const items = entries.map(({ text: name, glyph, click }) =>
      h("button", { class: "themes-menu-item", attrs: { type: "button", role: "menuitem", tabindex: -1 }, onclick: () => (close(true), click()) }, icon(glyph, 16), name),
    );
    popup = h("div", { class: "themes-menu", attrs: { id, role: "menu", popover: "manual", "aria-label": text } }, ...items);
    popup.addEventListener("keydown", (event) => {
      if (event.key === "Tab") return close(false);
      const next = arrowTarget(event, items, "column");
      if (event.key === "Escape") close(true);
      else if (next) next.focus();
      else return;
      event.preventDefault();
      event.stopPropagation();
    });
    popup.addEventListener("focusout", ({ relatedTarget }) => relatedTarget !== opener && !popup?.contains(relatedTarget as Node | null) && close(false));
    opener.after(popup);
    popup.showPopover();
    place(popup, opener.getBoundingClientRect(), 4);
    opener.setAttribute("aria-expanded", "true");
    opener.setAttribute("aria-controls", id);
    items[0]?.focus();
    addEventListener("scroll", gone, { capture: true, passive: true });
    addEventListener("resize", gone);
  }

  const gone = () => close(false);

  function close(back: boolean): void {
    const old = popup;
    if (!old) return;
    popup = undefined;
    removeEventListener("scroll", gone, { capture: true });
    removeEventListener("resize", gone);
    opener.setAttribute("aria-expanded", "false");
    opener.removeAttribute("aria-controls");
    if (back) opener.focus();
    old.remove();
  }

  return {
    element: h("div", { class: "themes-more" }, opener),
    enable: (on) => {
      if (!on) close(false);
      opener.disabled = !on;
    },
    name: (label) => opener.setAttribute("aria-label", label),
  };
}
