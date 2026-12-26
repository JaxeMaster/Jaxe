// The settings of everyday use, on the Play page as well. They are the rows of their own pages, built by the same code
// from the same values, so that a change in one place shows in the other. jaxe.ps1 has no such group.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { h, newId } from "../../dom.ts";
import { settingRow, type View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import { rows, type Page, type Placed } from "../../state/schema.ts";

/** In the order of the group: the picture, its pace, then what the start shows. */
export const EVERYDAY: readonly string[] = ["Resolution", "Upscaler", "UpscaleQuality", "FrameRate", "FrameGen", "Overlay", "Intro"];

/** Those of them that the launcher has, with their pages. */
export const everydayRows = (): Placed[] => EVERYDAY.flatMap((key) => rows.get(key) ?? []);

/** The way to all settings of a page. */
function pageLink(app: App, page: Page): HTMLElement {
  const name = t(`nav.${page.key}`);
  return button({ text: name, glyph: page.icon, look: "ghost", tip: t("play.everydayPage", name), click: () => app.show(page.key) });
}

export function everydaySection(app: App): View {
  const [label, more] = [newId("everyday"), newId("everyday")];
  const placed = everydayRows();
  const views = placed.map(({ row }) => settingRow(app, row));
  const pages = [...new Set(placed.map(({ page }) => page))];
  const element = h(
    "section",
    { class: "section play-everyday" },
    h(
      "div",
      { class: "play-head" },
      h("h2", { class: "eyebrow", attrs: { id: label } }, t("play.everyday")),
      h("div", { class: "play-everyday-pages", attrs: { role: "group", "aria-labelledby": more } }, h("span", { attrs: { id: more } }, t("play.everydayAll")), ...pages.map((page) => pageLink(app, page))),
    ),
    h("div", { class: "card play-everyday-rows", attrs: { role: "group", "aria-labelledby": label } }, ...views.map((view) => view.element)),
  );
  return {
    element,
    sync: () => {
      for (const view of views) view.sync();
      element.hidden = views.every((view) => view.element.hidden);
    },
    close: () => views.forEach((view) => view.close?.()),
  };
}
