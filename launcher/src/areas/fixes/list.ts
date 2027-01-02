// The fixes under each other: Update-FixRows and the buttons of each card.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { h } from "../../dom.ts";
import { chip, item, itemList } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { say, t, type Text } from "../../state/i18n.ts";
import { fixAbout, fixState } from "./texts.ts";

export interface Fix {
  key: string;
  icon: string;
}

function fixRow(app: App, { key, icon: glyph }: Fix, always: boolean): View {
  // One at a time: a second click must not meet what the first has not changed yet.
  let working = false;
  const run = async (action: "apply" | "reset") => {
    if (working) return;
    working = true;
    const said = await (action === "apply" ? app.run<Text | null>("fixes.apply", { key }) : app.run<Text | null>("fixes.reset", { key }));
    working = false;
    if (said) app.toast(say(said), action === "reset" ? "E777" : undefined);
  };
  const title = t(`fix.${key}.title`);
  const state = chip("");
  const apply = button({ text: t("ui.apply"), click: () => void run("apply") });
  const reset = button({ text: t("ui.reset"), look: "ghost", click: () => void run("reset") });
  const element = item({ glyph, title, text: t(`fix.${key}.desc`), end: [state, reset, apply] });
  element.classList.add("fixes-item");
  const [mark, about] = [element.querySelector(".item-icon")!, element.querySelector(".item-about")!];

  return {
    element,
    sync: () => {
      const row = app.facts.known.fixes?.rows.find((own) => own.key === key);
      element.hidden = !always && !!row?.hidden;
      about.textContent = fixAbout(key, row);
      state.hidden = !row;
      if (row) state.textContent = fixState(row);
      state.classList.toggle("good", !!row?.on);
      mark.classList.toggle("good", !!row?.on);

      const { editable } = app.settings;
      const focused = [apply, reset].find((own) => own === document.activeElement);
      const act = t(row?.act === "disable" ? "ui.fixDisable" : "ui.apply");
      apply.firstElementChild!.textContent = act;
      apply.setAttribute("aria-label", `${act}: ${title}`);
      reset.setAttribute("aria-label", `${t("ui.reset")}: ${title}`);
      apply.hidden = !row?.act;
      reset.hidden = !row?.reset;
      apply.disabled = reset.disabled = !editable;
      // "Apply" gives way to "Reset" and back.
      if (focused?.hidden) [reset, apply].find((own) => !own.hidden)?.focus();
    },
  };
}

/** `always`: also one that has no use on this PC, as in the search. */
export function fixList(app: App, fixes: readonly Fix[], always = false): View {
  const views = fixes.map((fix) => fixRow(app, fix, always));
  return {
    element: h("div", { class: "card panel fixes-list" }, itemList(...views.map((view) => view.element))),
    sync: () => views.forEach((view) => view.sync()),
  };
}
