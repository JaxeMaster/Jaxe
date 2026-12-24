import type { App } from "../app.ts";
import { setTip } from "../controls/tooltip.ts";
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { t, upper } from "../state/i18n.ts";
import { schema } from "../state/schema.ts";
import { isOn } from "../state/values.ts";
import { tweaks, type Counts } from "./sidebar.ts";

/** The bar at the bottom. Starting the game is not ported, so Play explains instead of pretending. */
export function dock(app: App) {
  let first: string | undefined;
  const why = `${t("app.play")}. ${t("app.playSub")}`;
  const explain = () => app.toast(why, "E946");
  const chip = h("button", { class: "tweak-chip", attrs: { type: "button" }, onclick: () => first && app.show(first) });
  const updates = h("input", {
    attrs: { type: "checkbox" },
    onchange: () => app.edit({ CheckUpdatesOnPlay: updates.checked ? "On" : "Off" }),
  });
  // The English texts call it "Check Updates" as a tool and "Check for updates" here; the languages have one for both.
  const label = t("tool.Check Updates");
  const check = h("label", { class: "check" }, updates, h("span", { class: "check-box" }, icon("E73E", 14)), h("span", { class: "check-text" }, label === "Check Updates" ? "Check for updates" : label));
  setTip(check, t("ui.checkOnPlayTip"));
  const play = h(
    "button",
    { class: "play", attrs: { type: "button", "aria-disabled": "true", "aria-keyshortcuts": "F5" }, onclick: explain },
    icon("E768", 21),
    h("span", { class: "play-text" }, upper(t("btn.play").replace(/\s*-\s*F5$/, ""))),
    h("span", { class: "play-key", attrs: { "aria-hidden": "true" } }, "F5"),
  );
  setTip(play, why);
  const status = h("button", { class: "dock-icon", attrs: { type: "button", "aria-label": t("nav.Play") }, onclick: () => app.show("Play") }, icon("E946", 22));

  return {
    element: h(
      "section",
      { class: "dock", attrs: { "aria-label": t("nav.Play") } },
      status,
      h(
        "div",
        { class: "dock-text" },
        h("div", { class: "dock-head" }, h("span", { class: "eyebrow" }, t("footer.launchWith")), chip),
        h("p", { class: "dock-summary" }, h("strong", {}, t("app.play")), h("span", { class: "dock-more" }, t("app.playSub"))),
      ),
      check,
      play,
    ),
    play: explain,
    sync: (counts: Counts) => {
      const total = [...counts.values()].reduce((sum, n) => sum + n, 0);
      first = schema.pages.find((page) => counts.get(page.key))?.key;
      chip.hidden = !total;
      chip.textContent = tweaks(total);
      updates.checked = isOn(app.settings.values, "CheckUpdatesOnPlay");
      updates.disabled = !app.settings.editable;
    },
  };
}
