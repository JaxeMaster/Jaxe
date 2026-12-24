// The search results: the settings themselves, ready to change, and the tools and fixes that match.
import type { App } from "../app.ts";
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { allCards, searchEntries } from "../state/entries.ts";
import { t, upper } from "../state/i18n.ts";
import { isPorted, schema } from "../state/schema.ts";
import { searcher } from "../state/search.ts";
import { cardGrid, pageName, rowView } from "./page.ts";
import type { View } from "./row.ts";

/** Searches the texts of the language of now. Make a new one when it changes. */
export function resultsFor(app: App): (query: string) => View {
  const cards = allCards();
  const search = searcher(searchEntries(cards));

  return (query) => {
    const hits = new Set(search(query));
    const views: View[] = [];
    let settings = 0;
    let others = 0;
    let live = true;
    const groups = schema.pages.flatMap((page) => {
      const found = page.sections.flatMap((section) => section.rows).filter((row) => hits.has(row.key));
      const foundCards = cards.filter((card) => card.page === page.key && hits.has(card.id));
      const count = found.length + foundCards.length;
      if (!count) return [];
      settings += found.length;
      others += foundCards.length;
      if (found.length && !isPorted(page)) live = false;
      const own = found.map((row) => rowView(app, page, row));
      views.push(...own);
      return h(
        "section",
        { class: "section" },
        h("h2", { class: "result-page" }, icon(page.icon, 15), `${upper(pageName(page))}   ${count}`, !isPorted(page) && h("span", { class: "tag" }, t(own.length ? "app.readOnly" : "app.notPorted"))),
        own.length ? h("div", { class: "card rows" }, ...own.map((view) => view.element)) : cardGrid(foundCards),
      );
    });

    // The old launcher's text says that changes are live, which holds for ported pages only.
    const found = t(`${live ? "search" : "app"}.found.${settings === 1 ? "one" : "many"}`, settings);
    const more = t("search.found.cards", others);
    const summary = !settings && !others ? t("search.none") : [settings > 0 && found, others > 0 && more].filter(Boolean).join(" ");
    return {
      element: h("div", {}, h("header", { class: "page-head" }, h("div", {}, h("h1", {}, t("search.title")), h("p", { attrs: { role: "status" } }, summary))), ...groups),
      sync: () => {
        for (const view of views) view.sync();
      },
    };
  };
}
