// The search results: the settings themselves, ready to change, and the tools and fixes that match.
import type { App } from "../app.ts";
import { each } from "../areas/index.ts";
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { allCards, searchEntries, type Card } from "../state/entries.ts";
import { t } from "../state/i18n.ts";
import { schema, type Page, type Row } from "../state/schema.ts";
import { searcher } from "../state/search.ts";
import { pageName, toolGrid } from "./page.ts";
import { settingRow, type View } from "./row.ts";

/** Searches the texts of the language of now. Make a new one when it changes. */
export function resultsFor(app: App): (query: string) => View {
  const cards = allCards();
  const search = searcher(searchEntries(cards));

  return (query) => {
    const hits = new Set(search(query));
    const groups = schema.pages.flatMap((page) => {
      const rows = page.sections.flatMap((section) => section.rows).filter((row) => hits.has(row.key));
      const found = cards.filter((card) => card.page === page.key && hits.has(card.id));
      return rows.length + found.length ? [group(app, page, rows, found)] : [];
    });
    const summary = h("p", { attrs: { role: "status" } });
    return {
      element: h("div", {}, h("header", { class: "page-head" }, h("div", {}, h("h1", {}, t("search.title")), summary)), ...groups.map((view) => view.element)),
      sync: () => {
        for (const view of groups) view.sync();
        const settings = groups.reduce((sum, view) => sum + view.settings(), 0);
        const others = groups.reduce((sum, view) => sum + view.others, 0);
        const found = t(`search.found.${settings === 1 ? "one" : "many"}`, settings);
        const more = t("search.found.cards", others);
        const text = !settings && !others ? t("search.none") : [settings > 0 && found, others > 0 && more].filter(Boolean).join(" ");
        // Only when it is another one: a screen reader reads it out again each time it is set.
        if (summary.textContent !== text) summary.textContent = text;
      },
      close: () => groups.forEach((view) => view.close?.()),
    };
  };
}

/** What was found of one page. Rows come and go with the settings, as they do on their page. */
function group(app: App, page: Page, rows: readonly Row[], found: readonly Card[]): View & { settings(): number; others: number } {
  const own = rows.map((row) => settingRow(app, row));
  // A page of its own cards, such as Fixes, shows the matching ones itself.
  const parts = found.length ? (page.key === "Tools" ? [toolGrid(app, found)] : each("cards", page.key).map((make) => make(app, found))) : [];
  const name = h("span");
  const list = h("div", { class: "card rows" }, ...own.map((view) => view.element));
  const element = h("section", { class: "section" }, h("h2", { class: "result-page" }, icon(page.icon, 15), name), list, ...parts.map((view) => view.element));
  const views = [...own, ...parts];
  // The keys of an action are changed right here too, like a setting.
  const live = page.key === "Controls" ? found.length : 0;
  const settings = () => own.filter((view) => !view.element.hidden).length;
  return {
    element,
    settings: () => settings() + live,
    others: found.length - live,
    sync: () => {
      for (const view of views) view.sync();
      const count = settings();
      list.hidden = !count;
      element.hidden = !(count + found.length);
      name.textContent = `${pageName(page)}   ${count + found.length}`;
    },
    close: () => views.forEach((view) => view.close?.()),
  };
}
