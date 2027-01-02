import type { App } from "../app.ts";
import { button } from "../controls/button.ts";
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { t } from "../state/i18n.ts";

/** Says above the page why settings cannot be changed or were not saved, for as long as that is so. */
export function banner(app: App) {
  const element = h("div", { class: "banner", attrs: { role: "alert" } });
  let now = "";
  return {
    element,
    sync: () => {
      const { state, error } = app.settings;
      const key = state !== "ready" ? `app.${state}` : error === "busy" ? "app.saveBusy" : error === "failed" ? "app.saveFailed" : "";
      if (key === now) return;
      now = key;
      if (!key) return element.replaceChildren();
      const retry = state === "ready" && button({ text: t("app.retry"), glyph: "E72C", click: () => void app.settings.flush() });
      element.replaceChildren(h("div", { class: "banner-box" }, icon("E7BA", 20), h("p", {}, t(key)), ...(retry ? [retry] : [])));
    },
  };
}
