// The pages: the finished ones with live settings, the others with what they will hold.
import type { App } from "../app.ts";
import { button } from "../controls/button.ts";
import { ask } from "../controls/dialog.ts";
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { allCards, type Card } from "../state/entries.ts";
import { choiceText, t, upper } from "../state/i18n.ts";
import { isPorted, type Page, type Row } from "../state/schema.ts";
import { isChanged, resetChanges, shown } from "../state/values.ts";
import { openKeybindsGuide, openSwitchesGuide } from "./guides.ts";
import { rowHelp, settingRow, type View } from "./row.ts";

export const pageName = (page: Page) => t(`nav.${page.key}`);

function pageHead(title: string, text: string, ...actions: HTMLElement[]): HTMLElement {
  return h("header", { class: "page-head" }, h("div", {}, h("h1", {}, title), h("p", {}, text)), actions.length > 0 && h("div", { class: "page-actions" }, ...actions));
}

function card(title: string, views: readonly View[]): HTMLElement {
  return h("section", { class: "section" }, h("h2", { class: "eyebrow" }, upper(title)), h("div", { class: "card rows" }, ...views.map((view) => view.element)));
}

/** A setting of a page that is not ported: what is saved, without a control. */
function readOnlyRow(app: App, row: Row): View {
  const value = h("span", { class: "row-value" });
  const dot = h("span", { class: "dot", attrs: { role: "img", "aria-label": t("ui.changed") } });
  const own = rowHelp(app, row.key);
  const element = h(
    "div",
    { class: "row read-only", attrs: { "data-key": row.key }, onpointerenter: () => app.describe(row.key) },
    h("div", { class: "row-text" }, h("div", { class: "row-name" }, dot, h("span", {}, t(`lbl.${row.key}`)))),
    value,
    own.more,
    own.help,
  );
  return {
    element,
    sync: () => {
      dot.hidden = !isChanged(row, app.settings.values);
      value.textContent = choiceText(row.key, shown(row, app.settings.values));
      own.sync(element);
    },
  };
}

export const rowView = (app: App, page: Page, row: Row): View => (isPorted(page) ? settingRow(app, row) : readOnlyRow(app, row));

/** The box that says a page or a group of cards cannot be used yet. */
export function notPorted(text: string): HTMLElement {
  return h("div", { class: "notice" }, icon("E90F", 20), h("div", {}, h("strong", {}, t("app.notPorted")), h("p", {}, text)));
}

export function cardGrid(cards: readonly Card[]): HTMLElement {
  return h(
    "ul",
    { class: "cards" },
    ...cards.map(({ glyph, name, text }) => h("li", { class: "card tool" }, h("span", { class: "tool-icon" }, icon(glyph, 18)), h("div", {}, h("h3", {}, name), h("p", {}, text)))),
  );
}

async function resetPage(app: App, page: Page): Promise<void> {
  if (!(await ask(t("msg.resetTab")))) return;
  app.edit(resetChanges(page.sections.flatMap((section) => section.rows)));
  app.toast(t("ui.tabReset", pageName(page)), "E777");
}

function settingsPage(app: App, page: Page): View {
  const ported = isPorted(page);
  const views: View[] = [];
  const sections = page.sections.map((section) => {
    const own = section.rows.map((row) => rowView(app, page, row));
    views.push(...own);
    return card(t(`sec.${section.title}`), own);
  });
  const reset = button({ text: t("btn.resetTab"), glyph: "E777", look: "ghost", click: () => void resetPage(app, page) });
  const actions: HTMLElement[] = [];
  if (page.key === "System" || page.key === "Controls") {
    actions.push(button({ text: t("btn.controls").replace(/^\?\s*/, ""), glyph: "E765", click: () => openKeybindsGuide(app) }));
  }
  if (page.key === "System") actions.push(button({ text: t("btn.switches"), glyph: "E8FD", click: () => openSwitchesGuide(app) }));
  if (ported) actions.push(reset);
  return {
    element: h("div", {}, pageHead(t(`page.${page.key}.title`), t(`page.${page.key}.sub`), ...actions), !ported && notPorted(t("app.notPorted.settings")), ...sections),
    sync: () => {
      reset.disabled = !app.settings.editable;
      for (const view of views) view.sync();
    },
  };
}

function cardPage(page: Page): View {
  const groups = Map.groupBy(
    allCards().filter((item) => item.page === page.key),
    (item) => item.group,
  );
  const parts = [...groups].map(([group, cards]) => h("section", { class: "section" }, group && h("h2", { class: "eyebrow" }, upper(group)), cardGrid(cards)));
  return {
    element: h("div", {}, pageHead(t(`page.${page.key}.title`), t(`page.${page.key}.sub`)), notPorted(t(`app.notPorted.${page.key}`)), ...parts),
    sync: () => {},
  };
}

export const pageView = (app: App, page: Page): View => (page.settings ? settingsPage(app, page) : cardPage(page));
