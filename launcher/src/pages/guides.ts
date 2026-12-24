// The two references: the game's keys, and every JAXE_ switch.
import type { App } from "../app.ts";
import { button } from "../controls/button.ts";
import { openDialog } from "../controls/dialog.ts";
import { setTip } from "../controls/tooltip.ts";
import { h, newId } from "../dom.ts";
import { t, upper } from "../state/i18n.ts";
import { schema } from "../state/schema.ts";
import { switchValue, withSwitch } from "../state/values.ts";

export function openKeybindsGuide(app: App): void {
  const cards = schema.keybinds.map(({ title, keyWidth, keys }) => {
    const list = h("dl", { class: "keys" }, ...keys.map(([key, action]) => h("div", {}, h("dt", {}, h("kbd", {}, t(`g.${key}`))), h("dd", {}, t(`g.${action}`)))));
    list.style.setProperty("--keys", `${keyWidth}px`);
    return h("section", { class: "card guide-card" }, h("h3", {}, t(`g.${title}`)), list);
  });
  // The first two cards on the left, as in the PowerShell launcher.
  const body = h("div", { class: "guide", attrs: { tabindex: 0 } }, h("p", { class: "guide-note" }, t("ctl.note")), h("div", { class: "guide-columns" }, h("div", {}, ...cards.slice(0, 2)), h("div", {}, ...cards.slice(2))));
  void openDialog({
    title: t("ctl.title"),
    width: 980,
    height: 760,
    body,
    buttons: [
      { text: t("ctl.open"), glyph: "E70F", click: () => app.open("bindings") },
      { text: t("ui.close"), look: "accent", first: true },
    ],
  });
}

export function openSwitchesGuide(app: App): void {
  const list = () => app.settings.values.Extra ?? "";
  let picked: (typeof schema.switches)[number] | undefined;

  const name = h("h3", { class: "mono" });
  const text = h("p", {}, t("sw.pick"));
  const status = h("p", { class: "switch-status", attrs: { role: "status" } }, t("sw.status"));
  const label = newId("value");
  const input = h("input", { class: "text mono", attrs: { type: "text", spellcheck: "false", autocomplete: "off", id: label }, onkeydown: (event) => event.key === "Enter" && insert() });
  const insertButton = button({ text: t("sw.insert"), glyph: "E710", look: "accent", click: () => insert() });

  const table = h("tbody");
  const lines = schema.switches.map((entry) => {
    const value = h("td", { class: "mono" });
    const about = h("td", { class: "switch-text" }, t(`sw.${entry.name}`));
    const line = h(
      "tr",
      {
        attrs: { tabindex: -1, "aria-selected": "false" },
        onclick: () => pick(entry),
        ondblclick: () => insert(),
        onfocus: () => pick(entry),
      },
      h("td", { class: "mono" }, entry.name),
      value,
      about,
    );
    setTip(about, t(`sw.${entry.name}`));
    table.append(line);
    return { entry, line, value };
  });
  lines[0]!.line.tabIndex = 0;

  const showValues = () => {
    for (const { entry, value } of lines) {
      const own = switchValue(list(), entry.name);
      value.textContent = own ?? "–";
      value.classList.toggle("own", own !== undefined);
    }
  };
  const pick = (entry: (typeof schema.switches)[number]) => {
    if (picked === entry) return;
    picked = entry;
    for (const other of lines) {
      const on = other.entry === entry;
      other.line.setAttribute("aria-selected", String(on));
      other.line.tabIndex = on ? 0 : -1;
    }
    name.textContent = entry.name;
    text.textContent = t(`sw.${entry.name}`);
    input.value = switchValue(list(), entry.name) ?? entry.example;
  };
  const insert = () => {
    if (!picked) return void (status.textContent = t("sw.pickFirst"));
    const value = input.value.trim();
    if (value.includes(";")) return void (status.textContent = t("sw.semi"));
    app.edit({ Extra: withSwitch(list(), picked.name, value) });
    showValues();
    status.textContent = t("sw.added", picked.name, value);
  };
  table.addEventListener("keydown", (event) => {
    const at = lines.findIndex(({ entry }) => entry === picked);
    const steps: Record<string, number> = { ArrowUp: -1, ArrowDown: 1, PageUp: -10, PageDown: 10, Home: -lines.length, End: lines.length };
    if (event.key === "Enter") insert();
    else if (event.key in steps) lines[Math.max(0, Math.min(lines.length - 1, at + steps[event.key]!))]!.line.focus();
    else return;
    event.preventDefault();
  });

  showValues();
  insertButton.disabled = input.disabled = !app.settings.editable;
  const stop = app.settings.subscribe(showValues);
  const body = h(
    "div",
    { class: "switches" },
    h("p", { class: "guide-note" }, t("sw.note"), " ", t("app.swStock")),
    h(
      "div",
      { class: "card switch-table" },
      h("table", { attrs: { role: "grid" } }, h("thead", {}, h("tr", {}, ...["sw.colName", "app.swAdded", "sw.colDesc"].map((key) => h("th", { attrs: { scope: "col" } }, upper(t(key)))))), table),
    ),
    h("div", { class: "card switch-about" }, name, text),
    h("div", { class: "switch-insert" }, h("label", { attrs: { for: label } }, t("sw.value")), input, insertButton, status),
  );
  void openDialog({ title: t("sw.title"), width: 1120, height: 800, body, buttons: [{ text: t("ui.close"), first: true }] }).then(stop);
}
