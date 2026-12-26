// The sign over the whole window while a file is dragged over it: what dropping it does. Windows tells the backend of
// the file and not the page, which only hears which of the four it is.
import type { App } from "../../app.ts";
import { h } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { t } from "../../state/i18n.ts";
import type { Drag } from "./facts.ts";

/** How long a drop that did nothing keeps saying why. */
const STAYS = 3400;

/** The page may still get a move of the mouse from just before the drag. */
const SETTLES = 500;

/** Its icon, what it says and what it adds to that. */
const says: Record<Drag["what"], [glyph: string, title: string, about: string]> = {
  mod: ["E896", "addons.drag.mod", "addons.drag.modAbout"],
  several: ["E946", "addons.drag.several", "addons.drag.severalAbout"],
  other: ["E946", "addons.drag.other", "addons.drag.otherAbout"],
  busy: ["E916", "addons.drag.busy", "addons.drag.busyAbout"],
};

export function dragSign({ what }: Drag): HTMLElement {
  const [glyph, title, about] = says[what];
  return h("div", { class: "addons-drag-box" }, icon(glyph, 28), h("div", {}, h("p", { class: "addons-drop-title" }, t(title)), h("p", {}, t(about))));
}

export function followDrags(app: Pick<App, "facts">, signal: AbortSignal): void {
  // A popover is above the dialogs too.
  const sign = h("div", { class: "addons-drag", attrs: { popover: "manual", role: "status" } });
  document.body.append(sign);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let last: Drag | null | undefined = app.facts.known.drag;
  let since = 0;
  const hide = () => sign.matches(":popover-open") && sign.hidePopover();
  const stop = app.facts.subscribe((name) => {
    const drag = app.facts.known.drag;
    if (name !== "drag" || drag === last) return;
    last = drag;
    clearTimeout(timer);
    hide();
    if (!drag) return;
    sign.classList.toggle("no", drag.what !== "mod");
    sign.replaceChildren(dragSign(drag));
    sign.showPopover();
    since = performance.now();
    if (drag.dropped) timer = setTimeout(hide, STAYS);
  });
  // During a drag the mouse belongs to the other program. When that one died in the middle of it, nobody says so.
  const moved = ({ movementX, movementY }: PointerEvent) => {
    if (last && !last.dropped && (movementX || movementY) && performance.now() - since > SETTLES) hide();
  };
  addEventListener("pointermove", moved, { signal, passive: true });
  signal.addEventListener("abort", () => {
    stop();
    clearTimeout(timer);
    sign.remove();
  });
}
