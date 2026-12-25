// Mods of other people that Jaxe does not install itself: a list to search, and the way to each one's own page. Nothing is
// downloaded here. The backend knows the addresses, from schema/discover.json too.
import discover from "../../../schema/discover.json" with { type: "json" };
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { h } from "../../dom.ts";
import { chip, item, itemList, note, panel } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import { searcher } from "../../state/search.ts";
import type {} from "./facts.ts";

export type Kind = "all" | "mods" | "vise";

/** The mod menu loads what goes into its folders; the engine loads the rest from the mods folder. */
const kindOf = (folder: string): Kind => (folder === "mods" ? "mods" : "vise");

const names: Record<Kind, string> = { all: "addons.find.all", mods: "addons.find.mods", vise: "addons.find.vise" };

/** The mods that match, in the order of the list or the best first. */
export function matching(query: string, kind: Kind): typeof discover {
  const own = discover.filter(({ folder }) => kind === "all" || kindOf(folder) === kind);
  if (!query.trim()) return own;
  const entries = own.map(({ id, name, repo, file, folder }) => ({
    id,
    name,
    text: `${t(`discover.${id}`)} ${t(names[kindOf(folder)])}`,
    alias: [repo.split("/")[0]!, file, repo],
  }));
  return searcher(entries)(query).map((id) => own.find((one) => one.id === id)!);
}

/** "Find mods" on the Mods page. */
export function findCard(app: App): View {
  let kind: Kind = "all";
  const input = h("input", {
    class: "text addons-find",
    attrs: { type: "text", "aria-label": t("addons.find.search"), placeholder: t("addons.find.search"), spellcheck: "false", autocomplete: "off" },
    oninput: () => draw(),
    onkeydown: (event) => {
      if (event.key !== "Escape" || !input.value) return;
      event.stopPropagation();
      input.value = "";
      draw();
    },
  });
  const kinds = (["all", "mods", "vise"] as const).map((own) => {
    const element = button({ text: t(names[own]), look: "ghost", class: "addons-kind", click: () => ((kind = own), draw()) });
    return { own, element };
  });
  const list = h("div", {});
  const told = h("p", { class: "addons-about", attrs: { role: "status" } });

  const views = new Map(
    discover.map(({ id, name, repo, folder }) => {
      const there = chip(t("addons.find.there"), "good");
      const open = button({ text: t("addons.find.open"), glyph: "E71B", click: () => void app.run("addons.openFound", { key: id }) });
      open.setAttribute("aria-label", `${t("addons.find.open")}: ${name}`);
      const by = h("p", { class: "addons-by" }, `${t("addons.find.by", repo.split("/")[0]!)}  ·  ${t(names[kindOf(folder)])}`);
      const element = item({ glyph: kindOf(folder) === "mods" ? "E8A5" : "E74C", title: h("span", { class: "addons-found" }, name, there), text: h("div", {}, h("p", {}, t(`discover.${id}`)), by), end: [open] });
      return [id, { element, there }] as const;
    }),
  );

  function draw(): void {
    const hits = matching(input.value, kind);
    list.replaceChildren(itemList(...hits.map(({ id }) => views.get(id)!.element)));
    told.textContent = hits.length ? "" : t("addons.find.none");
    told.hidden = hits.length > 0;
    for (const { own, element } of kinds) element.setAttribute("aria-pressed", String(own === kind));
  }

  draw();
  return {
    element: panel(
      t("addons.find.title"),
      h("p", { class: "addons-about" }, t("addons.find.about")),
      h("div", { class: "addons-find-head" }, input, h("div", { class: "addons-kinds", attrs: { role: "group", "aria-label": t("addons.find.kinds") } }, ...kinds.map(({ element }) => element))),
      told,
      list,
      note(t("addons.find.warning"), "warn"),
    ),
    sync: () => {
      const known = app.facts.known.addons?.found ?? [];
      for (const [id, { there }] of views) there.hidden = !known.includes(id);
    },
  };
}
