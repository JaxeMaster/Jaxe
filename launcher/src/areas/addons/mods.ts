// The community mods on the Mods page: their versions and buttons.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { setTip } from "../../controls/tooltip.ts";
import { h } from "../../dom.ts";
import { note } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { say, t } from "../../state/i18n.ts";
import type { Extra } from "../area.ts";
import { mods, type Mod } from "./catalog.ts";
import type {} from "./facts.ts";

/** Add-AddonButton: beside the row's switch, the installed version and the buttons to delete it and to get the newest one. */
function modState(app: App, { key, name, repo, pin }: Mod): View {
  const version = h("span", { class: "addons-version" });
  const remove = button({ text: t("btn.deleteMod"), click: () => void app.job("addons.delete", { key }) });
  remove.setAttribute("aria-label", `${t("btn.deleteMod")}: ${name}`);
  const get = button({ text: " ", click: () => void app.job("addons.update", { key }) });
  const why = h("div", { class: "addons-out" });
  return {
    element: h("div", { class: "addons-mod" }, h("div", { class: "addons-get" }, version, remove, get), why),
    sync: () => {
      const { version: have = "", there = false, out = null } = app.facts.known.addons?.mods.find((mod) => mod.key === key) ?? {};
      version.textContent = have;
      // The focus would be lost with the button that was just used.
      if (!there && document.activeElement === remove) get.focus();
      remove.hidden = !there;
      const text = t(have || pin ? "btn.update" : "btn.install");
      get.lastElementChild!.textContent = text;
      get.setAttribute("aria-label", `${text}: ${name}`);
      setTip(get, [have, `github.com/${repo}`].filter(Boolean).join(", "));
      why.hidden = !out;
      why.replaceChildren(...(out ? [note(t("addons.outForNow", say(out)))] : []));
    },
  };
}

export const under: Record<string, Extra> = Object.fromEntries(mods.map((mod) => [mod.key, (app: App) => modState(app, mod)]));
