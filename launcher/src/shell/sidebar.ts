import type { App } from "../app.ts";
import { button } from "../controls/button.ts";
import { setTip } from "../controls/tooltip.ts";
import { arrowTarget, h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { t } from "../state/i18n.ts";
import { schema } from "../state/schema.ts";

/** Counts of changed settings by page. */
export type Counts = ReadonlyMap<string, number>;

export const tweaks = (count: number) => `${count} ${t(count === 1 ? "footer.tweak" : "footer.tweaks")}`;

export function sidebar(app: App) {
  const items = schema.pages.map((page, i) => {
    const count = h("span", { class: "nav-count" });
    const name = t(`nav.${page.key}`);
    const item = h(
      "button",
      { class: "nav-item", attrs: { type: "button", "aria-label": name, tabindex: -1 }, onclick: () => app.show(page.key) },
      icon(page.icon, 18),
      h("span", { class: "nav-name" }, name),
      count,
    );
    item.dataset.page = page.key;
    // The number keys open the first eight pages.
    setTip(item, i < 8 ? `${name}  (${i + 1})` : name, true);
    return { page, item, count, name };
  });
  const buttons = items.map(({ item }) => item);
  const pill = h("span", { class: "nav-pill" });
  const nav = h(
    "nav",
    {
      class: "nav",
      attrs: { "aria-label": t("app.pages") },
      onkeydown: (event) => {
        const next = arrowTarget(event, buttons, "column");
        if (!next) return;
        event.preventDefault();
        next.focus();
      },
    },
    pill,
    ...items.flatMap(({ page, item }) => (page.heading ? [h("h2", { class: "nav-group" }, t(page.heading)), item] : [item])),
  );

  // Buttons for things this launcher cannot do yet stay where they belong and say so.
  const later = (options: { class: string; label: string; why: string }, ...content: (Node | string)[]) => {
    const element = h("button", { class: `button ghost ${options.class}`, attrs: { type: "button", "aria-disabled": "true", "aria-label": options.label }, onclick: () => app.toast(options.why, "E946") }, ...content);
    setTip(element, options.why);
    return element;
  };
  const element = h(
    "aside",
    { class: "sidebar" },
    h("div", { class: "logo", attrs: { "data-tauri-drag-region": "deep" } }, h("span", { class: "logo-box" }, "j"), h("span", { class: "logo-name" }, "jaxe"), h("span", { class: "logo-plus" }, "+")),
    nav,
    h(
      "footer",
      { class: "sidebar-foot" },
      later(
        { class: "version", label: `${t("ui.version")} ${app.version}`, why: t("app.versions") },
        h("span", { class: "version-label" }, t("ui.version"), icon("E70D", 12)),
        h("span", { class: "version-number" }, app.version || "–"),
      ),
      later({ class: "square update", label: t("tool.Check Updates"), why: t("app.update") }, icon("E895", 16)),
      button({ text: t("ui.fluxerServer"), glyph: "E8BD", look: "ghost", class: "community", click: () => app.open("community") }),
    ),
  );

  let marked: HTMLElement | undefined;
  const placePill = () => {
    if (marked) pill.style.transform = `translateY(${marked.offsetTop}px)`;
  };
  // Small windows have lower entries.
  const resized = new ResizeObserver(() => {
    pill.classList.add("still");
    placePill();
  });
  resized.observe(nav);
  for (const item of buttons) resized.observe(item);

  return {
    element,
    /** Marks the open page; none while searching. */
    select: (key: string | undefined, tabStop: string) => {
      const move = !pill.hidden && pill.style.transform !== "";
      for (const { page, item } of items) {
        const on = page.key === key;
        if (on) item.setAttribute("aria-current", "page");
        else item.removeAttribute("aria-current");
        item.tabIndex = page.key === tabStop ? 0 : -1;
      }
      marked = items.find(({ page }) => page.key === key)?.item;
      pill.hidden = !marked;
      if (!marked) return;
      // It glides from page to page, but appears in place.
      pill.classList.toggle("still", !move);
      placePill();
      marked.scrollIntoView({ block: "nearest" });
    },
    count: (counts: Counts) => {
      for (const { page, item, count, name } of items) {
        const n = counts.get(page.key) ?? 0;
        count.textContent = n ? String(n) : "";
        count.hidden = !n;
        item.setAttribute("aria-label", n ? `${name}, ${tweaks(n)}` : name);
      }
    },
    focus: () => buttons.find((item) => item.tabIndex === 0)?.focus(),
  };
}
