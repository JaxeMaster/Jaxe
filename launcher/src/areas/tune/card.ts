// Tune on the Play page, an entry for `itemList` or `panel`: the frame rate to reach, what is going to happen, and what
// came of it.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { combo } from "../../controls/combo.ts";
import { h, newId } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { note } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { say, t } from "../../state/i18n.ts";
import type { TuneResult } from "./facts.ts";

const targets = ["30", "40", "45", "60", "75", "90", "120"];
/** The pick outlives the page, not the window. */
let target = "60";

export function tuneCard(app: App): View {
  const [title, about, unit] = [newId("tune"), newId("tune"), newId("tune")];
  const rate = combo({
    key: "FrameRate",
    choices: targets,
    labelledBy: `${title} ${unit}`,
    describedBy: about,
    pick: (value) => rate.show((target = value), targets),
  });
  const start = button({ text: t("ui.tuneBtn"), glyph: "E768", click: () => void app.job("tune.tune", { target: Number(target) }) });
  const undo = button({
    text: t("tune.undo"),
    glyph: "E7A7",
    look: "ghost",
    click: async () => {
      // Null when it was done.
      if ((await app.run("tune.undo")) === undefined) return;
      app.toast(t("tune.undone"), "E7A7");
      // The button is gone now, and the focus with it.
      start.focus();
    },
  });
  const result = h("div", { class: "tune-result", attrs: { role: "status" } });
  let shown: TuneResult | undefined;

  return {
    element: h(
      "div",
      { class: "item tune" },
      h("span", { class: "item-icon accent" }, icon("E916", 18)),
      h("div", { class: "item-text" }, h("div", { class: "item-title", attrs: { id: title } }, t("play.tune")), h("div", { class: "item-about", attrs: { id: about } }, t("play.tuneNote"))),
      h("div", { class: "action-row tune-start" }, rate.element, h("span", { class: "tune-unit", attrs: { id: unit } }, t("tune.fps")), start),
      result,
    ),
    sync: () => {
      rate.show(target, targets);
      rate.enable(app.settings.editable);
      start.disabled = !app.settings.editable;
      const last = app.facts.known.tune;
      result.hidden = !last;
      if (!last) return;
      if (last !== shown) result.replaceChildren(resultNote(last), h("ul", { class: "tune-runs" }, ...last.results.map((line) => h("li", {}, say(line)))), undo);
      shown = last;
      // Settings changed again since are the player's own.
      undo.hidden = !last.changes.some(({ key, to }) => app.settings.values[key] === to);
      undo.disabled = !app.settings.editable;
    },
  };
}

function resultNote({ head }: TuneResult): HTMLElement {
  if (head.key === "tune.kept") return note(say(head), "accent", "E73E");
  return note(say(head), head.key === "tune.closest" ? "plain" : "warn");
}
