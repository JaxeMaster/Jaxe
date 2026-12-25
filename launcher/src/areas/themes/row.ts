// Under the Theme setting: the player's own themes, and what can be done with them.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { segmented } from "../../controls/radio.ts";
import { arrowTarget, h, newId, setAttributes } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { chip, note } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { say, t } from "../../state/i18n.ts";
import { themeOf, type Look } from "../../theme/theme.ts";
import { isEditing, leaveEditor, openEditor } from "./editor.ts";
import type { OwnTheme, Themes } from "./facts.ts";
import { allowOwn, ownOff, stop } from "./look.ts";
import { menu } from "./menu.ts";
import { focused } from "./shelter.ts";

const none: Themes = { look: "redline", list: [], active: null, trial: null, theme: null };
const themes = (app: App): Themes => app.facts.known.themes ?? none;
/** The one the window shows, also while the player has not said yet whether it stays. */
const current = ({ active, trial }: Themes) => trial?.id ?? active;

async function use(app: App, { id, name, problem }: OwnTheme): Promise<void> {
  if (problem || !(await leaveEditor())) return;
  allowOwn();
  const onTrial = await app.run<boolean>("themes.use", { id });
  if (onTrial === false) app.toast(t("ui.themeSet", name), "E790");
}

async function duplicate(app: App, id: string): Promise<void> {
  if (!(await leaveEditor())) return;
  allowOwn();
  await app.run("themes.duplicate", { id });
}

async function importOne(app: App): Promise<void> {
  if (!(await leaveEditor())) return;
  allowOwn();
  await app.job("themes.import");
}

async function remove(app: App, id: string): Promise<void> {
  if (isEditing(id) && !(await leaveEditor())) return;
  await app.job("themes.delete", { id });
}

async function rename(app: App, { id, name: old }: OwnTheme): Promise<void> {
  if (isEditing(id) && !(await leaveEditor())) return;
  const input = h("input", {
    class: "text",
    attrs: { type: "text", maxlength: 60, autofocus: true, autocomplete: "off", spellcheck: "false", "aria-label": t("themes.name") },
    onfocus: () => input.select(),
    onkeydown: (event) => {
      if (event.key !== "Enter" || event.isComposing) return;
      event.preventDefault();
      input.closest("dialog")?.querySelector<HTMLElement>(".dialog-foot .accent")?.click();
    },
  });
  input.value = old;
  const buttons = [{ text: t("ui.btn.Cancel") }, { text: t("save.Rename"), look: "accent" as const }];
  const save = 1;
  if ((await openDialog({ title: t("themes.renameTitle", old), width: 460, body: h("div", { class: "themes-rename" }, input), buttons })) !== save) return;
  const name = input.value.trim();
  if (name && name !== old) await app.run("themes.rename", { id, name });
}

function row(app: App, id: string) {
  let one!: OwnTheme;
  const [name, about] = [h("span", { class: "themes-name" }), h("span", { class: "item-about" })];
  const disc = h("span", { class: "swatch" }, h("span", { class: "swatch-dot" }));
  const mark = h("span", { class: "themes-disc" }, disc, icon("E7BA", 18));
  const inUse = chip(t("themes.inUse"), "accent");
  const pick = h("button", { class: "themes-pick", attrs: { type: "button", role: "radio" }, onclick: () => void use(app, one) }, mark, h("span", { class: "item-text" }, h("span", { class: "item-title" }, name, inUse), about));
  const edit = button({ text: t("themes.edit"), glyph: "E70F", look: "ghost", click: () => void openEditor(app, id) });
  const send = button({ text: t("portable.out"), glyph: "EDE1", look: "ghost", click: () => void app.job("themes.export", { id }) });
  const more = menu(t("nav.grpMore"), [
    { text: t("themes.duplicate"), glyph: "E8C8", click: () => void duplicate(app, id) },
    { text: t("save.Rename"), glyph: "E70F", click: () => void rename(app, one) },
    { text: t("themes.openFolder"), glyph: "E8B7", click: () => void app.run("themes.folder") },
    { text: t("btn.deleteMod"), glyph: "E711", click: () => void remove(app, id) },
  ]);
  const drop = button({ text: t("btn.deleteMod"), glyph: "E711", look: "ghost", click: () => void remove(app, id) });
  const notes = h("div", { class: "themes-notes" });
  const element = h("div", { class: "themes-own" }, pick, h("div", { class: "action-row" }, edit, send, more.element, drop), notes);

  return {
    element,
    pick,
    sync(next: OwnTheme, isCurrent: boolean, enabled: boolean): void {
      one = next;
      const { problem, author, hasCss, base, accent, bg } = one;
      const broken = problem !== null;
      name.textContent = one.name;
      about.textContent = broken ? say(problem) : [author && t("themes.by", author), t("themes.on", base), hasCss && t("themes.withCss")].filter(Boolean).join(" · ");
      const { colors } = themeOf(base);
      disc.style.setProperty("--fill", bg ?? colors.Surface!);
      disc.style.setProperty("--edge", colors.Line2!);
      disc.style.setProperty("--dot", accent ?? colors.Accent!);
      element.classList.toggle("broken", broken);
      setAttributes(pick, { "aria-checked": String(isCurrent), "aria-disabled": broken ? "true" : undefined });
      inUse.hidden = !isCurrent;
      edit.hidden = send.hidden = more.element.hidden = broken;
      drop.hidden = !broken;
      for (const control of [pick, edit, drop]) control.disabled = !enabled;
      more.enable(enabled);
      for (const [control, text] of [
        [edit, t("themes.edit")],
        [send, t("portable.out")],
        [drop, t("btn.deleteMod")],
      ] as const)
        control.setAttribute("aria-label", `${text}: ${one.name}`);
      more.name(`${t("nav.grpMore")}: ${one.name}`);
      const lines = broken && isCurrent ? [t("themes.lastGood")] : one.notes.map(say);
      notes.replaceChildren(...lines.map((line) => note(line, broken ? "plain" : "warn")));
      notes.hidden = !lines.length;
    },
  };
}

const looks: Record<string, Look> = { Redline: "redline", Legacy: "legacy" };

/** Under the colours: how the built-in themes look apart from them. */
function lookLine(app: App) {
  const [title, about] = [newId("look"), newId("look")];
  const pick = (name: string) => {
    if (looks[name] === themes(app).look && current(themes(app)) === null) return;
    void ownOff(app, () => app.run("themes.look", { look: looks[name] }));
  };
  const names = Object.keys(looks);
  const control = segmented({ key: "Look", choices: names, labelledBy: title, describedBy: about, pick });
  return {
    element: h("div", { class: "themes-look" }, h("div", { class: "row-text" }, h("h3", { attrs: { id: title } }, t("themes.token.look")), h("p", { class: "themes-hint", attrs: { id: about } }, t("themes.lookAbout"))), control.element),
    sync(own: boolean, editable: boolean): void {
      control.show(names.find((name) => looks[name] === themes(app).look)!, names);
      // As with the colours: none of them is picked while one of the player's own is on.
      if (own) for (const item of control.element.children) item.setAttribute("aria-checked", "false");
      control.enable(editable);
    },
  };
}

export function ownThemes(app: App): View {
  const rows = new Map<string, ReturnType<typeof row>>();
  let shown = "";
  const title = newId("themes");
  const create = button({ text: t("themes.new"), glyph: "E710", click: () => void openEditor(app, null) });
  const bring = button({ text: t("portable.in"), glyph: "E8B5", click: () => void importOne(app) });
  const folder = button({ glyph: "E8B7", label: t("themes.folder"), look: "ghost", class: "square", click: () => void app.run("themes.folder") });
  const empty = h("p", { class: "themes-hint" }, t("themes.empty"));
  const list = h("div", {
    class: "themes-list",
    attrs: { role: "radiogroup", "aria-labelledby": title },
    onkeydown: (event) => {
      const picks = [...rows.values()].map(({ pick }) => pick);
      if (!picks.includes(event.target as HTMLButtonElement)) return;
      const next = arrowTarget(event, picks, "column");
      if (!next) return;
      event.preventDefault();
      // A theme can change the whole window, so the arrows only go to it. Enter or Space picks it.
      next.focus();
    },
    onfocusin: ({ target }) => {
      const picks = [...rows.values()].map(({ pick }) => pick);
      if (picks.includes(target as HTMLButtonElement)) for (const pick of picks) pick.tabIndex = pick === target ? 0 : -1;
    },
  });
  const look = lookLine(app);
  const element = h(
    "div",
    { class: "themes-under" },
    look.element,
    h("div", { class: "themes-bar" }, h("h3", { attrs: { id: title } }, t("themes.title")), h("div", { class: "action-row" }, create, bring, folder)),
    empty,
    list,
  );

  // The built-in themes are another group of the same choice: picking one there turns the own one off, also the one
  // that is its base, which is no change of the setting.
  const builtIn = () => {
    if (current(themes(app)) === null) stop();
    else void ownOff(app, () => app.run("themes.use", { id: null }));
  };
  let swatches: HTMLElement | null | undefined;
  function follow(on: boolean): void {
    if (swatches === undefined) {
      swatches = element.closest(".row")?.querySelector<HTMLElement>(".swatches") ?? null;
      swatches?.addEventListener("click", (event) => (event.target as Element).closest("[role='radio']") && builtIn());
      // An arrow key picks too. The group has already acted on it.
      swatches?.addEventListener("keydown", (event) => event.defaultPrevented && builtIn());
    }
    if (!on || !swatches) return;
    for (const item of swatches.children) item.setAttribute("aria-checked", "false");
    const name = swatches.parentElement?.querySelector(".swatch-name");
    if (name) name.textContent = t("themes.yours");
  }

  return {
    element,
    sync() {
      const known = themes(app);
      const { editable } = app.settings;
      const on = current(known);
      follow(on !== null);
      look.sync(on !== null, editable);
      create.disabled = bring.disabled = !editable;
      empty.hidden = known.list.length > 0;
      list.hidden = !known.list.length;
      const ids = known.list.map(({ id }) => id);
      for (const id of rows.keys()) if (!ids.includes(id)) rows.delete(id);
      for (const one of known.list) {
        if (!rows.has(one.id)) rows.set(one.id, row(app, one.id));
        rows.get(one.id)!.sync(one, one.id === on, editable);
      }
      if (ids.join("\n") !== shown) {
        shown = ids.join("\n");
        const had = focused();
        const inside = had !== undefined && list.contains(had);
        list.replaceChildren(...ids.map((id) => rows.get(id)!.element));
        if (inside) (had.isConnected ? had : create).focus();
      }
      // One stop for Tab.
      const picks = ids.map((id) => rows.get(id)!.pick);
      const stop = picks.find((pick) => pick === focused()) ?? picks[Math.max(0, ids.indexOf(on ?? ""))];
      for (const pick of picks) pick.tabIndex = pick === stop ? 0 : -1;
    },
  };
}
