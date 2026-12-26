// The theme editor: a panel beside the window, which shows every change at once. It stands in a shelter, so it can be
// used whatever the theme does to the page.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { combo } from "../../controls/combo.ts";
import { setTip } from "../../controls/tooltip.ts";
import { h, newId, pageScale } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { note } from "../../pages/parts.ts";
import { say, t, type Text } from "../../state/i18n.ts";
import { schema } from "../../state/schema.ts";
import { normalize } from "../../state/search.ts";
import { startOf, themeOf, type CustomTheme } from "../../theme/theme.ts";
import { cssValue, groups, tokens, type Token } from "../../theme/tokens.ts";
import { Draft, isSame, valueOf, type Part } from "./draft.ts";
import { cssField, fontList, partName, tokenField, wordsField, type Field, type Owner } from "./fields.ts";
import { allowOwn, preview, whenStopped } from "./look.ts";
import { focused, openShelter } from "./shelter.ts";

/** What the editor has open. It outlives the window's contents, which are built again for another language. */
interface Session {
  /** Null for a theme without a file. */
  id: string | null;
  draft: Draft;
  /** The last css without an error. Only that is shown. */
  css: string;
  /** What the file has and a save changes. */
  notes: Text[];
  comments: boolean;
  /** Not shown, after the player took it back. */
  hidden: boolean;
  folded: boolean;
  open: Set<string>;
  query: string;
}

interface Panel {
  sync(): void;
  focus(): void;
  /** A question in place of the buttons. The number of the answer, -1 for none. */
  ask(text: string, answers: readonly string[]): Promise<number>;
  save(): Promise<boolean>;
  close(): void;
}

interface Read {
  theme: CustomTheme;
  notes: Text[];
  comments: boolean;
}

interface Saved {
  id: string | null;
  clashes: Part[];
  problem: Text | null;
}

const WIDTH = 360;
/** What the window's contents need beside the panel. With less, the panel stands over them. */
const LEAST = 560;
/** Where it stands over the window, the window's own buttons stay in reach. */
const BUTTONS = 48;
const CHECK_AFTER = 250;

let session: Session | undefined;
let panel: Panel | undefined;
/** What had the focus before the editor. */
let before: HTMLElement | undefined;

const unsaved = () => session !== undefined && session.draft.isChanged;

/** Whether the editor has this theme. */
export const isEditing = (id: string): boolean => session?.id === id;

function begin(app: App, start: Pick<Session, "id" | "notes" | "comments">, theme: CustomTheme): void {
  const last = session;
  session = { ...start, draft: new Draft(theme), css: theme.css ?? "", hidden: false, folded: false, open: last?.open ?? new Set(["colors"]), query: "" };
  before = focused();
  mount(app);
  panel?.focus();
}

/** "Neon 2" when there is a "Neon". */
export function freeName(name: string, taken: readonly string[]): string {
  const lower = new Set(taken.map((other) => other.toLowerCase()));
  for (let n = 1; ; n++) {
    const next = n === 1 ? name : `${name} ${n}`;
    if (!lower.has(next.toLowerCase())) return next;
  }
}

const names = (app: App) => app.facts.known.themes?.list.map(({ name }) => name) ?? [];

/** Opens a theme, or a new one that begins with the built-in theme and the look that are set. */
export async function openEditor(app: App, id: string | null): Promise<void> {
  if (session && id !== null && session.id === id) return panel?.focus();
  if (!(await leaveEditor())) return;
  if (id === null) {
    const { name: base } = themeOf(app.settings.values.Theme ?? "");
    const theme: CustomTheme = { name: freeName(t("themes.newName"), names(app)), base };
    const look = app.facts.known.themes?.look;
    return begin(app, { id, notes: [], comments: false }, look === "redline" ? { ...theme, shape: { look } } : theme);
  }
  const read = await app.run<Read>("themes.read", { id });
  if (read) begin(app, { id, notes: read.notes, comments: read.comments }, read.theme);
}

/** Closes the editor. False when the player goes on editing instead. */
export async function leaveEditor(): Promise<boolean> {
  if (unsaved() && panel) {
    const answer = await panel.ask(t("themes.unsaved", session!.draft.now.name), [t("themes.saveIt"), t("themes.discard"), t("themes.goOn")]);
    if (answer === 0 ? !(await panel.save()) : answer !== 1) return false;
  }
  panel?.close();
  panel = session = undefined;
  preview(undefined);
  if (before?.isConnected) before.focus();
  return true;
}

/** Once the window is built, again for another language. */
export function startEditor(app: App, signal: AbortSignal): void {
  if (session) mount(app);
  signal.addEventListener("abort", () => {
    panel?.close();
    panel = undefined;
  });
}

function mount(app: App): void {
  panel?.close();
  panel = openPanel(app, session!);
  panel.sync();
}

/** Asks the browser what a theme's colours come to: many follow others. */
function colorProbe(): { element: HTMLElement; read(theme: CustomTheme): (token: Token) => string } {
  const colors = tokens.filter(({ type }) => type === "color");
  const spots = new Map(colors.map((token) => [token.id, h("i")]));
  const element = h("div", { class: "themes-shelter", attrs: { hidden: true } }, ...spots.values());
  for (const { id, var: name, derived } of colors) spots.get(id)!.style.setProperty("color", `var(${name}${derived ? `, ${derived}` : ""})`);
  return {
    element,
    read: (theme) => {
      const start = startOf(theme);
      for (const token of colors) {
        const value = cssValue(token, valueOf(theme, `colors.${token.id}`)) ?? cssValue(token, start.get(token.id));
        if (value) element.style.setProperty(token.var!, value);
        else element.style.removeProperty(token.var!);
      }
      return ({ id }) => getComputedStyle(spots.get(id)!).color;
    },
  };
}

function openPanel(app: App, session: Session): Panel {
  let question: ((answer: number) => void) | undefined;
  let saving = false;
  let checking: ReturnType<typeof setTimeout> | undefined;
  const probe = colorProbe();
  let color = probe.read(session.draft.now);

  const owner: Owner = {
    set: (part, value) => {
      session.draft.set(part, value);
      changed();
    },
    color: (token) => color(token),
    picture: async () => (await app.run<string | null>("themes.image")) ?? undefined,
  };

  // The theme itself, then the groups of the catalogue, then the css.
  const base = combo({ key: "Theme", choices: schema.themes.map(({ name }) => name), labelledBy: "themes-base", describedBy: "themes-base-about", pick: (name) => owner.set("base", name) });
  const baseField: Field = {
    element: h(
      "div",
      { class: "themes-field wide" },
      h("span", { class: "themes-label", attrs: { id: "themes-base" } }, partName("base")),
      base.element,
      h("p", { class: "themes-hint", attrs: { id: "themes-base-about" } }, t("themes.baseAbout")),
    ),
    words: partName("base"),
    sync: (theme) => base.show(themeOf(theme.base).name, schema.themes.map(({ name }) => name)),
  };
  const css = cssField(owner, () => (saveButton.disabled ? closeButton : saveButton).focus());
  const own = [wordsField("name", owner), wordsField("author", owner), baseField];
  const sections = [
    ...groups.map((group) => ({ id: group.id, name: t(`themes.group.${group.id}`), fields: group.tokens.map((token) => tokenField(group.id, token, owner)), parts: group.tokens.map((token) => `${group.id}.${token.id}`) })),
    { id: "css", name: partName("css"), fields: [css], parts: ["css"] },
  ].map((section) => {
    const count = h("span", { class: "themes-count" });
    const element = h(
      "details",
      { class: "themes-group", ontoggle: () => session.query || (element.open ? session.open.add(section.id) : session.open.delete(section.id)) },
      h("summary", {}, icon("E70D", 12), h("span", { class: "themes-group-name" }, section.name), count),
      h("div", { class: "themes-fields" }, ...section.fields.map((field) => field.element)),
    );
    element.open = session.open.has(section.id);
    return { ...section, element, count };
  });
  const fields = [...own, ...sections.flatMap((section) => section.fields)];

  const search = h("input", {
    class: "text",
    attrs: { type: "text", placeholder: t("themes.search"), "aria-label": t("themes.search"), spellcheck: "false", autocomplete: "off" },
    oninput: () => {
      session.query = search.value;
      filter();
    },
    onkeydown: (event) => {
      if (event.key !== "Escape" || !search.value) return;
      event.preventDefault();
      event.stopPropagation();
      search.value = session.query = "";
      filter();
    },
  });
  search.value = session.query;
  const nothing = h("p", { class: "themes-hint", attrs: { role: "status" } });

  function filter(): void {
    const words = normalize(session.query).split(" ").filter(Boolean);
    const fits = (text: string) => words.every((word) => normalize(text).includes(word));
    for (const field of own) field.element.hidden = !fits(field.words);
    for (const { id, name, element, fields } of sections) {
      const all = fits(name);
      for (const field of fields) field.element.hidden = !all && !fits(field.words);
      element.hidden = fields.every((field) => field.element.hidden);
      element.open = words.length ? !element.hidden : session.open.has(id);
    }
    nothing.textContent = fields.every((field) => field.element.hidden) ? t("themes.nothing", session.query.trim()) : "";
  }

  const title = newId("title");
  const heading = h("h2", { attrs: { id: title, tabindex: -1 } });
  const state = h("p", { class: "themes-state", attrs: { role: "status" } });
  const foldButton = button({ glyph: "E70D", label: t("themes.fold"), look: "ghost", class: "square", click: () => fold(!session.folded) });
  const closeButton = button({ glyph: "E711", label: t("themes.closeEditor"), look: "ghost", class: "square", click: () => void leaveEditor() });
  const undo = button({ glyph: "E7A7", label: t("themes.undo"), look: "ghost", class: "square", click: () => back("undo") });
  const redo = button({ glyph: "E7A7", label: t("themes.redo"), look: "ghost", class: "square themes-redo", click: () => back("redo") });
  const discard = button({ text: t("themes.discard"), look: "ghost", click: () => back("discard") });
  const saveButton = button({ text: t("themes.saveIt"), glyph: "E74E", look: "accent", click: () => void save() });

  const shown = note(t("themes.hidden"), "warn");
  shown.append(button({ text: t("themes.showAgain"), glyph: "E890", click: () => (session.hidden = false, changed(), search.focus()) }));
  const remarks = h("div", { class: "themes-notes" }, shown, session.comments && note(t("themes.comments")), ...session.notes.map((line) => note(say(line), "warn")));
  const notesFor = () => {
    shown.hidden = !session.hidden;
    remarks.hidden = [...remarks.children].every((child) => (child as HTMLElement).hidden);
  };

  const main = h("div", { class: "themes-main" }, h("div", { class: "themes-search" }, icon("E721", 16), search), h("div", { class: "themes-scroll" }, remarks, nothing, h("div", { class: "themes-fields" }, ...own.map((field) => field.element)), ...sections.map((section) => section.element)));
  const foot = h("footer", { class: "themes-foot" }, undo, redo, h("span", { class: "themes-gap" }), discard, saveButton);
  const box = h(
    "section",
    { class: "themes-editor", attrs: { "aria-labelledby": title }, onkeydown: (event) => onKey(event) },
    h("header", { class: "themes-head" }, h("div", { class: "themes-title" }, heading, state), foldButton, closeButton),
    main,
    foot,
    probe.element,
    fontList(),
  );
  const shelter = openShelter("editor", box);

  function onKey(event: KeyboardEvent): void {
    // Outside it would leave the search of the page.
    if (event.key === "Escape") return event.stopPropagation();
    if (!event.ctrlKey || event.altKey || event.metaKey) return;
    const key = event.key.toLowerCase();
    const target = event.target;
    const typing = target instanceof HTMLTextAreaElement || (target instanceof HTMLInputElement && target.type === "text");
    if (key === "s" && !event.shiftKey) void save();
    else if (key === "f" && !event.shiftKey && !main.hidden && !question) search.select();
    // A box to type in has its own.
    else if (typing || question) return;
    else if (key === "z" && !event.shiftKey) back("undo");
    else if (key === "y" || key === "z") back("redo");
    else return;
    event.preventDefault();
  }

  function back(how: "undo" | "redo" | "discard"): void {
    session.draft[how]();
    changed();
  }

  /** What is shown while the css in the box has an error is the css before. */
  function show(): void {
    if (session.hidden) return;
    const { now } = session.draft;
    preview((now.css ?? "") === session.css ? now : { ...now, css: session.css });
  }

  function changed(): void {
    show();
    sync();
  }

  function checkCss(): void {
    clearTimeout(checking);
    const text = session.draft.now.css ?? "";
    if (text === session.css) return css.say(undefined);
    checking = setTimeout(async () => {
      const problem = await app.run<Text | null>("themes.check", { css: text });
      if ((session.draft.now.css ?? "") !== text || problem === undefined) return;
      css.say(problem ? say(problem) : undefined);
      if (problem) return;
      session.css = text;
      show();
    }, CHECK_AFTER);
  }

  function sync(): void {
    const { draft } = session;
    const { now, isChanged } = draft;
    color = probe.read(now);
    shelter.paint(now.base);
    for (const field of fields) field.sync(now);
    for (const { count, parts } of sections) {
      const set = parts.filter((part) => valueOf(now, part) !== undefined).length;
      count.textContent = set ? t("themes.setCount", set) : "";
    }
    heading.textContent = now.name;
    state.textContent = t(session.id === null ? "themes.notSaved" : isChanged ? "themes.changed" : "themes.savedState");
    // The focus does not get lost with a button that turns off.
    const keep = focused();
    undo.disabled = !draft.canUndo;
    redo.disabled = !draft.canRedo;
    discard.disabled = !isChanged;
    saveButton.disabled = saving || (session.id !== null && !isChanged);
    if (keep instanceof HTMLButtonElement && keep.disabled) (keep === undo ? redo : undo.disabled ? search : undo).focus();
    notesFor();
    checkCss();
  }

  async function save(): Promise<boolean> {
    if (saving || question) return false;
    saving = true;
    sync();
    try {
      return await write();
    } finally {
      saving = false;
      if (panel === self) sync();
    }
  }

  async function write(): Promise<boolean> {
    let { id } = session;
    let over = false;
    for (;;) {
      const { now, saved } = session.draft;
      const reply = await app.run<Saved>("themes.save", { id, was: id === null ? {} : saved, now, over });
      if (!reply) return false;
      if (reply.id !== null) {
        session.id = reply.id;
        session.comments = false;
        session.hidden = false;
        session.draft.keep(now);
        allowOwn();
        app.toast(t("themes.saved", now.name), "E74E");
        return true;
      }
      const why = reply.problem ? t("themes.brokenSince", say(reply.problem)) : t("themes.changedSince", reply.clashes.map(partName).join(", "));
      const answer = await ask(why, [t("themes.saveOver"), t("themes.saveNew"), t("themes.goOn")]);
      if (answer === 0) over = true;
      else if (answer === 1) {
        id = null;
        session.draft.set("name", freeName(now.name, names(app)));
      } else return false;
    }
  }

  function ask(text: string, answers: readonly string[]): Promise<number> {
    question?.(-1);
    fold(false);
    const keep = focused();
    return new Promise((resolve) => {
      const id = newId("question");
      const asking = h(
        "div",
        {
          class: "themes-question",
          attrs: { role: "alertdialog", "aria-labelledby": id },
          onkeydown: (event) => {
            if (event.key !== "Escape") return;
            event.preventDefault();
            event.stopPropagation();
            question?.(-1);
          },
        },
        h("p", { attrs: { id } }, text),
        h("div", { class: "action-row" }, ...answers.map((answer, i) => button({ text: answer, look: i ? "normal" : "accent", click: () => question?.(i) }))),
      );
      question = (answer) => {
        question = undefined;
        asking.remove();
        main.inert = foot.inert = false;
        if (keep?.isConnected) keep.focus();
        resolve(answer);
      };
      main.inert = foot.inert = true;
      foot.after(asking);
      asking.querySelector("button")!.focus();
    });
  }

  /** Beside the window's contents where there is room, else over them. Folded, only its head is there. */
  function dock(): void {
    const room = innerWidth / pageScale() - WIDTH;
    const beside = !session.folded && room >= LEAST;
    document.getElementById("app")!.style.right = beside ? `${WIDTH}px` : "";
    box.classList.toggle("over", !beside);
    shelter.put({ inset: beside ? "0 0 0 auto" : session.folded ? `${BUTTONS}px 12px auto auto` : `${BUTTONS}px 0 0 auto`, width: `${WIDTH}px`, "max-width": "100%" });
  }

  function fold(folded: boolean): void {
    if (question && folded) return;
    session.folded = folded;
    main.hidden = foot.hidden = folded;
    box.classList.toggle("folded", folded);
    const label = t(folded ? "themes.unfold" : "themes.fold");
    foldButton.setAttribute("aria-label", label);
    foldButton.setAttribute("aria-expanded", String(!folded));
    setTip(foldButton, label);
    dock();
  }

  /** The file changed in another program, and nothing here would get lost. */
  const facts = app.facts.subscribe((name) => {
    const { active, trial, theme } = app.facts.known.themes ?? {};
    if (name !== "themes" || saving || !theme || trial || active !== session.id) return;
    const { draft } = session;
    if (draft.isChanged || isSame(theme, draft.saved)) return;
    session.draft = new Draft(theme);
    session.css = theme.css ?? "";
    changed();
  });
  whenStopped(() => {
    session.hidden = true;
    sync();
  });
  // Also when the size of the text changes, which is no change of the window's size.
  const resized = new ResizeObserver(dock);
  resized.observe(document.documentElement);
  filter();
  fold(session.folded);
  show();

  const self: Panel = {
    sync,
    focus: () => {
      fold(false);
      heading.focus();
    },
    ask,
    save,
    close: () => {
      question?.(-1);
      clearTimeout(checking);
      facts();
      whenStopped(() => {});
      resized.disconnect();
      document.getElementById("app")!.style.right = "";
      shelter.close();
    },
  };
  return self;
}
