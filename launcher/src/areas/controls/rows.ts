// One action with its keys: a click on a key changes it, the cross takes it away, + adds one.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { setTip } from "../../controls/tooltip.ts";
import { h } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type { GameControls } from "./facts.ts";
import { keyText } from "./keys.ts";
import { askKey } from "./press.ts";
import { actionAbout, actionName, defaults, isChanged, matches, MOST_KEYS, sharedWith } from "./rules.ts";

/** Why nothing can be changed now, or undefined. */
export function locked(app: App): string | undefined {
  const { controls, game } = app.facts.known;
  if (game?.running) return t("controls.running");
  if (!controls || controls.unreadable) return t("controls.unreadable");
  return controls.problems.length || controls.encoding ? t("controls.repairFirst") : undefined;
}

let last: Promise<unknown> = Promise.resolve();

/** Saves the keys of these actions, one save after the other. Whether it worked. */
async function saveKeys(app: App, change: () => Record<string, readonly string[]>): Promise<boolean> {
  const mine = last.then(async () => {
    const changes = change();
    return (await app.run("controls.keys", changes)) !== undefined && changes;
  });
  last = mine.catch(() => {});
  const changes = await mine;
  const saved = changes !== false;
  if (saved) app.toast(t("controls.saved", Object.keys(changes).map(actionName).join(", ")));
  return saved;
}

export interface KeyRow extends View {
  /** Shows the row only when the action or one of its keys has what was typed. Whether it does. */
  filter(query: string): boolean;
}

export function keyRow(app: App, action: string): KeyRow {
  const name = actionName(action);
  const about = actionAbout(action);
  const dot = h("span", { class: "dot", attrs: { role: "img", "aria-label": t("ui.changed") } });
  setTip(dot, t("ui.changed"));
  const shared = h("p", { class: "keys-shared" });
  const keys = h("div", { class: "keys-list", attrs: { role: "group", "aria-label": name } });
  const add = button({ glyph: "E710", label: t("controls.named", name, t("controls.add"), "").replace(/[\s:]+$/, ""), look: "ghost", class: "square", click: () => void ask(undefined) });
  setTip(add, t("controls.add"));
  const back = button({ glyph: "E777", label: `${name} - ${t("ui.resetSetting")}`, look: "ghost", class: "square", click: () => void save(() => defaults[action]!, "add") });
  const element = h("div", { class: "row keys-row" }, h("div", { class: "row-text" }, h("div", { class: "row-name" }, dot, h("span", {}, name)), about ? h("p", { class: "row-hint whole" }, about) : null, shared), h("div", { class: "row-control" }, keys, add, back));
  let shown = "";
  let texts: string[] = [];

  const now = (): readonly string[] => app.facts.known.controls?.keys[action] ?? [];
  /** The button of a key, or + where the key is gone. */
  const focus = (key: string) => (keys.querySelector<HTMLElement>(`[data-key-name="${CSS.escape(key)}"]`) ?? add).focus();

  async function save(next: () => readonly string[], then: string): Promise<void> {
    if (await saveKeys(app, () => ({ [action]: next() }))) focus(then);
  }

  async function ask(old: string | undefined): Promise<void> {
    if (locked(app)) return;
    const before = now();
    const changes = await askKey(app, action, old);
    if (!changes || !(await saveKeys(app, () => changes))) return focus(old ?? "add");
    focus(changes[action]!.find((key) => !before.includes(key)) ?? "add");
  }

  function key(one: string, { printed }: GameControls, isLocked: boolean, others: readonly string[]): HTMLElement {
    const text = keyText(one, printed);
    const change = h("button", { class: "key-name", attrs: { type: "button", "data-key-name": one, "aria-label": t("controls.named", name, t("controls.replace"), text) }, onclick: () => void ask(one) }, others.length ? icon("E7BA", 13) : null, h("span", {}, text));
    const remove = h("button", { class: "key-remove", attrs: { type: "button", "aria-label": t("controls.named", name, t("controls.remove"), text) }, onclick: () => void save(() => now().filter((own) => own !== one), "add") }, icon("E711", 11));
    change.disabled = remove.disabled = isLocked;
    return h("span", { class: `key${others.length ? " shared" : ""}` }, change, remove);
  }

  return {
    element,
    sync: () => {
      const controls = app.facts.known.controls;
      if (!controls) return;
      const isLocked = !!locked(app);
      const own = now();
      const doubles = own.map((one) => ({ one, others: sharedWith(controls.keys, action, one) }));
      texts = own.map((one) => keyText(one, controls.printed));
      const next = JSON.stringify([doubles, texts, isLocked]);
      if (next === shown) return;
      shown = next;
      keys.replaceChildren(...(own.length ? doubles.map(({ one, others }) => key(one, controls, isLocked, others)) : [h("span", { class: "keys-none" }, t("controls.unbound"))]));
      const lines = doubles.filter(({ others }) => others.length).map(({ one, others }) => t("controls.sharedWith", keyText(one, controls.printed), others.map(actionName).join(", ")));
      shared.textContent = lines.join(" ");
      shared.hidden = !lines.length;
      const changed = isChanged(controls.keys, action);
      dot.hidden = back.hidden = !changed;
      setTip(back, t("controls.resetOne", defaults[action]!.map((one) => keyText(one)).join(", ") || t("controls.unbound")));
      add.disabled = isLocked || own.length >= MOST_KEYS;
      back.disabled = isLocked;
    },
    filter: (query) => !(element.hidden = !matches(query, action, texts)),
  };
}
