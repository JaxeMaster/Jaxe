// The mods in the folders: what each one is, its switch and a way to delete it. The backend names them by numbers that
// stay with their files. src-tauri/src/addons/manage.rs
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { toggle } from "../../controls/toggle.ts";
import type { Control } from "../../controls/types.ts";
import { h, newId } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { note, panel } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { say, t } from "../../state/i18n.ts";
import { searcher } from "../../state/search.ts";
import { same } from "../../state/values.ts";
import { sizeText } from "./add.ts";
import type { InstalledMod } from "./facts.ts";
import { openModOrder } from "./order.ts";

/** Fewer than these are seen at a glance. */
const MANY = 6;

const folders = { mods: "addons.own.inMods", bin: "addons.own.inBin", shared: "addons.own.inShared" } as const;

interface Line {
  element: HTMLElement;
  sync(mod: InstalledMod): void;
}

function line(app: App, { id, name }: InstalledMod): Line {
  const [title, about] = [newId("mod"), newId("mod")];
  const facts = h("p", { attrs: { id: about } });
  const why = h("p", { class: "addons-own-why" });
  const load: Control = toggle({
    key: "Mods",
    choices: ["Off", "On"],
    labelledBy: title,
    describedBy: about,
    pick: (choice) => void app.run("addons.switchMod", { id, on: choice === "On" }),
  });
  const remove = button({ glyph: "E74D", label: `${t("btn.deleteMod")}: ${name}`, look: "ghost", class: "square", click: () => void app.job("addons.deleteMod", { id }) });
  const element = h(
    "li",
    { class: "item addons-own" },
    h("span", { class: "item-icon plain" }, icon("E8A5", 18)),
    h("div", { class: "item-text" }, h("div", { class: "item-title", attrs: { id: title } }, name), h("div", { class: "item-about" }, facts, why)),
    h("div", { class: "action-row" }, load.element, remove),
  );
  return {
    element,
    sync: (mod) => {
      const product = mod.product && !same(mod.product, name) ? mod.product : "";
      facts.textContent = [product, mod.version && t("addons.own.version", mod.version), sizeText(mod.size), t(folders[mod.folder])].filter(Boolean).join("  ·  ");
      why.hidden = !mod.why;
      why.textContent = mod.why ? say(mod.why) : "";
      why.classList.toggle("warn", mod.on === true);
      load.element.hidden = mod.on === null;
      if (mod.on !== null) load.show(mod.on ? "On" : "Off", []);
      remove.hidden = !mod.own;
      element.classList.toggle("off", mod.on === false);
    },
  };
}

/** "Installed mods" on the Mods page. */
export function installedCard(app: App): View {
  const lines = new Map<number, Line>();
  const list = h("ul", { class: "item-list addons-installed" });
  const none = h("p", { class: "addons-about" });
  const told = h("div", { class: "addons-own-notes" });
  const find = h("input", {
    class: "text addons-find",
    attrs: { type: "text", "aria-label": t("addons.own.search"), placeholder: t("addons.own.search"), spellcheck: "false", autocomplete: "off" },
    oninput: () => sync(),
    onkeydown: (event) => {
      if (event.key !== "Escape" || !find.value) return;
      event.stopPropagation();
      find.value = "";
      sync();
    },
  });
  const order = button({ text: t("tool.Mod Order"), glyph: "E8FD", click: () => void openModOrder(app) });
  const count = h("p", { class: "addons-about addons-own-count", attrs: { role: "status" } });
  let last = "";

  function sync(): void {
    const { mods = [], broken = null, stops = false } = app.facts.known.addons?.installed ?? {};
    const off = same(app.settings.values["Mods"] ?? "", "Off");
    find.hidden = mods.length < MANY && !find.value;
    order.hidden = mods.every(({ on }) => on === null) && !broken;
    // Nothing is drawn again without a reason: the focus stays, and so does what a screen reader is at.
    const state = JSON.stringify([mods, broken, stops, off, find.value]);
    if (state === last) return;
    last = state;

    const hits = find.value.trim() ? new Set(searcher(mods.map((mod) => ({ id: String(mod.id), name: mod.name, text: `${mod.product} ${t(folders[mod.folder])}` })))(find.value)) : undefined;
    const shown = mods.filter(({ id }) => hits?.has(String(id)) ?? true);
    for (const [id, own] of lines) {
      if (shown.some((mod) => mod.id === id)) continue;
      // The next one takes the focus, or the card's own button when it was the last.
      if (own.element.contains(document.activeElement)) (own.element.nextElementSibling ?? own.element.previousElementSibling)?.querySelector<HTMLElement>("button:not([hidden])")?.focus();
      own.element.remove();
      lines.delete(id);
    }
    shown.forEach((mod, at) => {
      let own = lines.get(mod.id);
      if (!own) lines.set(mod.id, (own = line(app, mod)));
      own.sync(mod);
      if (list.children[at] !== own.element) list.insertBefore(own.element, list.children[at] ?? null);
    });
    list.hidden = shown.length === 0;
    none.hidden = shown.length > 0;
    none.textContent = t(mods.length ? "addons.own.noHit" : "addons.own.none");
    const on = mods.filter(({ loads }) => loads).length;
    count.hidden = !mods.length;
    count.textContent = off || stops ? t("addons.own.countNone", mods.length) : broken ? t("addons.own.countOnly", mods.length) : t("addons.own.count", on, mods.length);
    told.replaceChildren(
      ...(broken ? [note(h("div", {}, ...broken.map((text) => h("p", {}, say(text))), h("p", {}, t(stops ? "addons.own.broken" : "addons.own.badRule"))), "bad")] : []),
      ...(off && mods.length ? [note(t("addons.add.modsOff"), "warn")] : []),
    );
  }

  const element = panel(t("addons.own.title"), h("div", { class: "addons-own-head" }, count, find, order), told, none, list);
  // The player may have changed something in the folders.
  const look = () => {
    if (app.settings.state !== "none") void app.run("addons.look");
  };
  window.addEventListener("focus", look);
  look();
  return { element, sync, close: () => window.removeEventListener("focus", look) };
}
