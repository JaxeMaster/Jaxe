// The search results: the settings themselves, ready to change, and the tools, fixes, cards and switches that match.
// The best hit comes first: the pages in the order of their best hit, and what was found of a page in that order too.
import type { App } from "../app.ts";
import { hardwareCard } from "../areas/hardware/card.ts";
import { each } from "../areas/index.ts";
import { switchesFor } from "../areas/launch/switches.ts";
import { assistantsCard } from "../areas/mcp/card.ts";
import { folderCard } from "../areas/play/folder.ts";
import { quickSetup } from "../areas/play/index.ts";
import { profileSection } from "../areas/play/profiles.ts";
import { sessionCard } from "../areas/play/session.ts";
import { setupsCard } from "../areas/play/setups.ts";
import { button } from "../controls/button.ts";
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { allCards, foundByPage, searchEntries, type Card, type Found } from "../state/entries.ts";
import { t } from "../state/i18n.ts";
import type { Page } from "../state/schema.ts";
import { searcher } from "../state/search.ts";
import { openSwitchesGuide } from "./guides.ts";
import { pageName, toolGrid } from "./page.ts";
import { item, itemList } from "./parts.ts";
import { settingRow, type View } from "./row.ts";

/** The cards of Play and System as their page shows them, by their ids in the search. */
const pageCards: Record<string, (app: App) => View> = {
  "Play/folder": folderCard,
  "Play/hardware": hardwareCard,
  "Play/profiles": profileSection,
  "Play/quick": quickSetup,
  "Play/session": sessionCard,
  "Play/setups": setupsCard,
  "System/assistants": assistantsCard,
};

/** The switches that were found, each with the way to its row in the guide. */
function switchList(app: App, found: readonly Card[]): View {
  const rows = found.map(({ name, text }) =>
    item({ glyph: "E8FD", title: h("span", { class: "mono" }, name), text, end: [button({ text: t("btn.switches"), label: `${t("btn.switches")}: ${name}`, click: () => openSwitchesGuide(app, name) })] }),
  );
  return { element: h("div", { class: "card panel" }, itemList(...rows)), sync: () => {} };
}

/** What shows the cards that were found of a page. A page of its own cards, such as Fixes, shows them itself. */
function cardViews(app: App, page: Page, found: readonly Card[]): View[] {
  if (!found.length) return [];
  if (page.key === "Tools") return [toolGrid(app, found)];
  if (page.key === "Play") {
    const views = found.flatMap(({ id }) => (pageCards[id] ? [pageCards[id](app)] : []));
    return [{ element: h("div", { class: "play-page" }, ...views.map((view) => view.element)), sync: () => views.forEach((view) => view.sync()), close: () => views.forEach((view) => view.close?.()) }];
  }
  if (page.key === "System") {
    const switches = found.filter(({ id }) => !pageCards[id]);
    const views = found.flatMap(({ id }) => (pageCards[id] ? [pageCards[id](app)] : []));
    if (!switches.length) return views;
    return switches[0] === found[0] ? [switchList(app, switches), ...views] : [...views, switchList(app, switches)];
  }
  return each("cards", page.key).map((make) => make(app, found));
}

/** Searches the texts of the language of now. Make a new one when it changes. */
export function resultsFor(app: App): (query: string) => View {
  const cards = allCards();
  const search = searcher(searchEntries(cards));

  return (query) => {
    // The guide lists a switch only on a PC with a graphics card it is for, and two cards are there once known.
    const { hardware, mcp, shaderHeap } = app.facts.known;
    const listed = new Set(switchesFor(hardware?.generation).map(({ name }) => `Switches/${name}`));
    if (mcp?.clients.length) listed.add("System/assistants");
    if (shaderHeap) listed.add("Fixes/shaderHeap");
    const always = ({ page, id }: Card) => page !== "System" && id !== "Fixes/shaderHeap";
    const groups = foundByPage(search(query), cards, (card) => always(card) || listed.has(card.id)).map((found) => group(app, found));
    const summary = h("p", { attrs: { role: "status" } });
    return {
      element: h("div", {}, h("header", { class: "page-head" }, h("div", {}, h("h1", {}, t("search.title")), summary)), ...groups.map((view) => view.element)),
      sync: () => {
        for (const view of groups) view.sync();
        const settings = groups.reduce((sum, view) => sum + view.settings(), 0);
        const others = groups.reduce((sum, view) => sum + view.others, 0);
        const found = t(`search.found.${settings === 1 ? "one" : "many"}`, settings);
        // Not search.found.cards, which names tools and fixes only.
        const more = t("app.foundMore", others);
        const text = !settings && !others ? t("search.none") : [settings > 0 && found, others > 0 && more].filter(Boolean).join(" ");
        // Only when it is another one: a screen reader reads it out again each time it is set.
        if (summary.textContent !== text) summary.textContent = text;
      },
      close: () => groups.forEach((view) => view.close?.()),
    };
  };
}

/** What was found of one page. Rows come and go with the settings, as they do on their page. */
function group(app: App, { page, rows, cards: found, cardsFirst }: Found): View & { settings(): number; others: number } {
  const own = rows.map((row) => settingRow(app, row));
  const parts = cardViews(app, page, found);
  const name = h("span");
  const list = h("div", { class: "card rows" }, ...own.map((view) => view.element));
  const cardElements = parts.map((view) => view.element);
  const element = h("section", { class: "section" }, h("h2", { class: "result-page" }, icon(page.icon, 15), name), ...(cardsFirst ? [...cardElements, list] : [list, ...cardElements]));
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
