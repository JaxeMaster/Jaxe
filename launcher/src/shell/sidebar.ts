import type { App } from "../app.ts";
import { each } from "../areas/index.ts";
import { button } from "../controls/button.ts";
import { setTip } from "../controls/tooltip.ts";
import { arrowTarget, h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { t } from "../state/i18n.ts";
import { schema } from "../state/schema.ts";
import { account } from "./account.ts";

/** Counts of changed settings by page. */
export type Counts = ReadonlyMap<string, number>;

export const tweaks = (count: number) => `${count} ${t(count === 1 ? "footer.tweak" : "footer.tweaks")}`;

/** Whether there was a window before: one that is built again in another language only has other words. */
let opened = false;

/**
 * Start-NavTextFx: the name of the picked page runs through the accent colours and settles on its own. Not in Redline: there
 * it is on a mark in the accent colour and could not be read meanwhile.
 */
function run(name: HTMLElement): void {
  const root = document.documentElement;
  if (root.dataset.look === "redline" || matchMedia("(prefers-reduced-motion: reduce)").matches || root.dataset.animations === "off") return;
  const speed = Number(getComputedStyle(root).getPropertyValue("--speed")) || 1;
  // Without a last colour it ends at the one the name has. A newer run takes the place of an older one.
  name.animate({ color: ["var(--accent2)", "var(--accent)"], offset: [0, 280 / 750] }, 750 / speed);
}

export function sidebar(app: App) {
  const items = schema.pages.map((page, i) => {
    const count = h("span", { class: "nav-count" });
    const name = t(`nav.${page.key}`);
    const label = h("span", { class: "nav-name" }, name);
    const item = h(
      "button",
      { class: "nav-item", attrs: { type: "button", "aria-label": name, tabindex: -1 }, onclick: () => app.show(page.key) },
      icon(page.icon, 18),
      label,
      count,
    );
    item.dataset.page = page.key;
    // The number keys open the first eight pages.
    setTip(item, i < 8 ? `${name}  (${i + 1})` : name, true);
    return { page, item, label, count, name };
  });
  const buttons = items.map(({ item }) => item);
  const pill = h("span", { class: "nav-pill" });
  const list = h("div", { class: "nav-list" }, ...items.flatMap(({ page, item }) => (page.heading ? [h("h2", { class: "nav-group" }, t(page.heading)), item] : [item])));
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
    list,
  );

  const version = h(
    "button",
    { class: "button ghost version", attrs: { type: "button", "aria-label": `${t("ui.version")} ${app.version}` }, onclick: () => app.tool("Switch Version") },
    h("span", { class: "version-label" }, t("ui.version"), icon("E70D", 12)),
    h("span", { class: "version-number" }, app.version || "–"),
  );
  setTip(version, t("tool.Switch Version"));
  const focus = () => buttons.find((item) => item.tabIndex === 0)?.focus();
  const login = account(app, focus);
  const element = h(
    "aside",
    { class: "sidebar" },
    h("div", { class: "logo", attrs: { "data-tauri-drag-region": "deep" } }, h("span", { class: "logo-box" }, "j"), h("span", { class: "logo-name" }, "jaxe"), h("span", { class: "logo-plus" }, "+")),
    nav,
    h(
      "footer",
      { class: "sidebar-foot" },
      login.element,
      version,
      button({ glyph: "E895", label: t("tool.Check Updates"), look: "ghost", class: "square update", click: () => app.tool("Check Updates") }),
      button({ text: t("ui.fluxerServer"), glyph: "fluxer", look: "ghost", class: "community", click: () => app.open("community") }),
    ),
  );

  let quiet = opened;
  opened = true;
  let marked: HTMLElement | undefined;
  const placePill = () => {
    if (marked) pill.style.transform = `translateY(${marked.offsetTop}px)`;
  };
  // Small windows have lower entries, and a theme can change the space between them.
  const resized = new ResizeObserver(() => {
    pill.classList.add("still");
    placePill();
  });
  resized.observe(nav);
  resized.observe(list);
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
      const picked = items.find(({ page }) => page.key === key);
      marked = picked?.item;
      pill.hidden = !marked;
      if (picked && !quiet) run(picked.label);
      quiet = false;
      if (!marked) return;
      // It glides from page to page, but appears in place.
      pill.classList.toggle("still", !move);
      placePill();
      marked.scrollIntoView({ block: "nearest" });
    },
    sync: (counts: Counts) => {
      login.sync();
      for (const { page, item, count, name } of items) {
        const [own] = each("badges", page.key).map((badge) => badge(app));
        const n = own?.count ?? counts.get(page.key) ?? 0;
        count.textContent = n ? String(n) : "";
        count.hidden = !n;
        item.setAttribute("aria-label", n ? `${name}, ${own?.text ?? tweaks(n)}` : name);
      }
    },
    focus,
  };
}
