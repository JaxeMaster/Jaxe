// A place no selector of a theme can reach. The css of a theme can hide or cover everything on the page, but what helps
// the player out of that has to stay usable: the editor and the question whether to keep a theme. They are in a shadow
// tree, where the page's style sheets do not apply, in the colours of the built-in theme. What stands above the page is an
// element within that tree, not the one that carries it: a theme can style the carrier, and put a ::before or ::after on
// it, but those stay under everything that is above the page.
// Not everything can be kept out: rules such as @property and @font-face count for shadow trees too. They can make a text
// here hard to see, so nothing that is dangerous when it is misread may depend on this place alone: see trial.ts.
import base from "../../styles/base.css?inline";
import contrast from "../../styles/contrast.css?inline";
import controls from "../../styles/controls.css?inline";
import parts from "../../styles/parts.css?inline";
import variables from "../../styles/theme.css?inline";
import own from "./shelter.css?inline";
import { tipsIn } from "../../controls/tooltip.ts";
import { h } from "../../dom.ts";
import { themeOf } from "../../theme/theme.ts";

let sheet: CSSStyleSheet | undefined;

function styles(): CSSStyleSheet {
  if (!sheet) {
    sheet = new CSSStyleSheet();
    // The variables have their values from styles/theme.css again, not those a theme set on :root.
    sheet.replaceSync([variables.replaceAll(":root", ".themes-shelter"), base, controls, parts, own, contrast].join("\n"));
  }
  return sheet;
}

/** An inline style that is important wins over every style sheet and every animation. */
function force(element: HTMLElement, styles: Record<string, string>): void {
  for (const [name, value] of Object.entries(styles)) element.style.setProperty(name, value, "important");
}

/** What has the focus, also in a shelter. */
export function focused(): HTMLElement | undefined {
  let at = document.activeElement;
  while (at?.shadowRoot?.activeElement) at = at.shadowRoot.activeElement;
  return at instanceof HTMLElement ? at : undefined;
}

export interface Shelter {
  root: ShadowRoot;
  /** Above everything again, and usable while a dialog is open: that makes all under it unusable. */
  raise(): void;
  /** Takes the colours of a built-in theme. */
  paint(theme: string): void;
  /** Its place in the window. */
  put(styles: Record<string, string>): void;
  close(): void;
}

export function openShelter(kind: string, content: HTMLElement): Shelter {
  const host = h("div", {});
  const root = host.attachShadow({ mode: "open" });
  // A dialog, as only that can stand above another one.
  const top = h("dialog", { attrs: { popover: "manual", role: "none" } });
  root.adoptedStyleSheets = [styles()];
  const inner = h("div", { class: `themes-shelter ${kind}` }, content);
  top.append(inner);
  root.append(top);
  tipsIn(root);
  // Scrolling does not leave a shadow tree by itself. An open list closes when what is under it moves.
  root.addEventListener("scroll", ({ target }) => (target as Element).closest?.("[popover]") || dispatchEvent(new Event("scroll")), { capture: true, passive: true });
  force(host, { all: "initial", display: "contents", direction: "ltr" });
  force(top, { all: "initial", display: "block", position: "fixed" });
  // What is above the page is not in the page's boxes, but it is only there when the root element is, and as large.
  const { documentElement: page } = document;
  force(page, { display: "block", content: "normal", "content-visibility": "visible", interactivity: "auto", transition: "none", zoom: page.style.zoom || "1" });
  page.append(host);
  top.showPopover();
  const raise = () => {
    const had = root.activeElement as HTMLElement | null;
    if (top.open) top.close();
    else top.hidePopover();
    if (document.querySelector("dialog:modal")) top.showModal();
    else top.showPopover();
    had?.focus();
  };
  return {
    root,
    raise,
    paint: (theme) => {
      for (const [role, color] of Object.entries(themeOf(theme).colors)) inner.style.setProperty(`--${role.toLowerCase()}`, color);
    },
    put: (styles) => force(top, styles),
    close: () => {
      // The dialog under it gets the focus back.
      if (top.open) top.close();
      host.remove();
    },
  };
}
