// The search results: the settings themselves, ready to change, and the tools and fixes that match.
import type { App } from "../app.ts";
import { each } from "../areas/index.ts";
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { allCards, searchEntries } from "../state/entries.ts";
import { t, upper } from "../state/i18n.ts";
import { visible } from "../state/rules.ts";
import { schema } from "../state/schema.ts";
import { searcher } from "../state/search.ts";
import { pageName, toolGrid } from "./page.ts";
import { settingRow, type View } from "./row.ts";

/** Searches the texts of the language of now. Make a new one when it changes. */
export function resultsFor(app: App): (query: string) => View {
  const cards = allCards();
  const search = searcher(searchEntries(cards));

  return (query) => {
    const hits = new Set(search(query));
    const world = app.world();
    const views: View[] = [];
    let settings = 0;
    let others = 0;
    const groups = schema.pages.flatMap((page) => {
      const rows = page.sections.flatMap((section) => section.rows).filter((row) => hits.has(row.key) && visible(row, world));
      const found = cards.filter((card) => card.page === page.key && hits.has(card.id));
      const count = rows.length + found.length;
      if (!count) return [];
      settings += rows.length;
      others += found.length;
      const own = rows.map((row) => settingRow(app, row));
      // A page of its own cards, such as Fixes, shows the matching ones itself.
      const parts = found.length ? (page.key === "Tools" ? [toolGrid(app, found)] : each("cards", page.key).map((make) => make(app, found))) : [];
      views.push(...own, ...parts);
      return h(
        "section",
        { class: "section" },
        h("h2", { class: "result-page" }, icon(page.icon, 15), `${upper(pageName(page))}   ${count}`),
        own.length > 0 && h("div", { class: "card rows" }, ...own.map((view) => view.element)),
        ...parts.map((view) => view.element),
      );
    });

    const found = t(`search.found.${settings === 1 ? "one" : "many"}`, settings);
    const more = t("search.found.cards", others);
    const summary = !settings && !others ? t("search.none") : [settings > 0 && found, others > 0 && more].filter(Boolean).join(" ");
    return {
      element: h("div", {}, h("header", { class: "page-head" }, h("div", {}, h("h1", {}, t("search.title")), h("p", { attrs: { role: "status" } }, summary))), ...groups),
      sync: () => views.forEach((view) => view.sync()),
      close: () => views.forEach((view) => view.close?.()),
    };
  };
}
