// NVIDIA's shader heap: what the driver has for the game, and the buttons that set it or take it back. The backend
// asks before it changes anything, and Windows asks after that.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { h } from "../../dom.ts";
import { chip, item } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type { HeapAct } from "./facts.ts";
import { heapAbout, heapState } from "./texts.ts";

export function heapCard(app: App): View {
  const title = t("fixes.heapTitle");
  const state = chip("");
  const about = h("span", { attrs: { role: "status" } });
  const run = (act: HeapAct) => void app.job("fixes.heap", { act });
  // Its text names the size, which comes with the state.
  const size = h("span", {});
  const set = h("button", { class: "button normal", attrs: { type: "button" }, onclick: () => run("set") }, size);
  const remove = button({ text: t("fixes.heapRemoveButton"), look: "ghost", click: () => run("remove") });
  const check = button({ text: t("fixes.heapCheck"), look: "ghost", click: () => void app.run("fixes.heapCheck") });
  remove.setAttribute("aria-label", `${t("fixes.heapRemoveButton")}: ${title}`);
  check.setAttribute("aria-label", `${t("fixes.heapCheck")}: ${title}`);
  const row = item({ glyph: "E950", title, text: about, end: [state, check, remove, set] });
  row.classList.add("fixes-item");
  const element = h("section", { class: "card panel fixes-list fixes-heap" }, row);

  return {
    element,
    sync: () => {
      const heap = app.facts.known.shaderHeap;
      element.hidden = !heap;
      if (!heap) return;
      state.textContent = heapState(heap);
      state.classList.toggle("good", heap.state === "set" && !heap.acts.includes("set"));
      const now = heapAbout(heap);
      // Only when it is another one: a screen reader reads it out again each time it is set.
      if (about.textContent !== now) about.textContent = now;

      const wanted = t("fixes.heapSetButton", heap.wantMb);
      size.textContent = wanted;
      set.setAttribute("aria-label", `${wanted}: ${title}`);
      const focused = [set, remove, check].find((own) => own === document.activeElement);
      set.hidden = !heap.acts.includes("set");
      remove.hidden = !heap.acts.includes("remove");
      check.hidden = heap.state !== "unknown";
      // Like the fixes below: not while the game runs or a start is under way.
      set.disabled = remove.disabled = !app.settings.editable;
      // "Set" gives way to "Remove" and back.
      if (focused?.hidden) [set, remove, check].find((own) => !own.hidden)?.focus();
    },
  };
}
