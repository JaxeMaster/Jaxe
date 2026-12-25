// The Changelog page: what this launcher adds, and the notes of the project's releases.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { combo } from "../../controls/combo.ts";
import { segmented } from "../../controls/radio.ts";
import { h, newId } from "../../dom.ts";
import type { View } from "../../pages/row.ts";
import { say, t } from "../../state/i18n.ts";
import type { Notes } from "./facts.ts";
import { blocks } from "./markdown.ts";
import { notesElements } from "./notes.ts";

/** The notes that came with the install, among the numbers of releases. */
const LOCAL = "local";

// What was open last, as long as the launcher runs.
let mode: "mods" | "release" = "mods";
let picked: string | undefined;
const known = new Map<string, Notes>();

export function changelogPage(app: App): View {
  const names = { mods: t("ui.log.mods"), release: t("ui.log.release") };
  const title = newId("log");
  const label = newId("version");
  const tabs = segmented({
    key: "",
    choices: [names.mods, names.release],
    labelledBy: title,
    describedBy: title,
    // Also when it is picked already: it tries again.
    pick: (name) => void open(name === names.release ? "release" : "mods"),
  });
  const versions = combo({ key: "", choices: [], labelledBy: label, describedBy: label, pick: (name) => choose(name) });
  const older = button({ text: t("release.older"), look: "ghost", click: () => void app.run("updates.releases", "older") });
  const page = button({ text: t("updates.page"), glyph: "E71B", look: "ghost", click: () => void app.run("updates.open", current()) });
  const tools = h("div", { class: "updates-tools" }, h("span", { class: "updates-label", attrs: { id: label } }, t("ui.version")), versions.element, older, page);
  const text = h("div", { class: "updates-notes" });
  const element = h("div", {}, h("div", { class: "updates-bar" }, h("span", { attrs: { id: title, hidden: true } }, t("page.Changelog.title")), tabs.element, tools), h("div", { class: "card updates-card" }, text));
  let shown = "";
  let choices: { id: string; name: string }[] = [];

  /** The release whose notes are open: the picked one, or the newest. */
  function current(): string | undefined {
    const facts = app.facts.known.releases;
    const isThere = picked === LOCAL ? facts?.local : facts?.list.some(({ id }) => id === picked);
    return isThere ? picked : facts?.local ? LOCAL : facts?.list[0]?.id;
  }

  /** Fills the card, once for each `key`. */
  function show(key: string, make: () => HTMLElement[]): void {
    if (shown === key) return;
    shown = key;
    text.replaceChildren(...make());
  }

  async function open(next: typeof mode): Promise<void> {
    mode = next;
    sync();
    if (mode === "release") await app.run("updates.releases", "any");
  }

  function choose(name: string): void {
    picked = choices.find((choice) => choice.name === name)?.id;
    sync();
  }

  function showVersions(id: string | undefined): void {
    const { list = [], local, more = false, loading = false } = app.facts.known.releases ?? {};
    const next = list.map((item) => ({ id: item.id, name: item.age === "same" ? `v${item.id}  (${t("release.installed")})` : `v${item.id}` }));
    if (local) next.unshift({ id: LOCAL, name: local });
    if (JSON.stringify(next) !== JSON.stringify(choices)) choices = next;
    tools.hidden = mode !== "release" || !choices.length;
    versions.show(choices.find((choice) => choice.id === id)?.name ?? "", choices.map(({ name }) => name));
    older.hidden = !more;
    older.disabled = loading;
    page.hidden = id === undefined || id === LOCAL;
  }

  function showRelease(id: string | undefined): void {
    const facts = app.facts.known.releases;
    const notes = id === undefined ? undefined : known.get(id);
    const loading = () => [h("p", {}, t("ui.loadingNotes"))];
    if (notes) show(`notes ${id}`, () => release(notes));
    else if (id !== undefined) {
      show(`loading ${id}`, () => {
        void load(id);
        return loading();
      });
    } else if (facts?.error) show(`error ${say(facts.error)}`, () => offline(say(facts.error!)));
    else if (facts && !facts.loading) show("empty", () => [h("p", {}, t("release.empty"))]);
    else show("loading", loading);
  }

  async function load(id: string): Promise<void> {
    const notes = await app.run<Notes>("updates.notes", id);
    if (notes) {
      known.set(id, notes);
      sync();
    } else if (shown === `loading ${id}`) show("failed", () => [h("p", {}, t("updates.offline"))]);
  }

  function release({ title: name, day, text: body }: Notes): HTMLElement[] {
    const head = h("header", {}, h("h2", { class: "updates-title" }, name), day && h("p", { class: "updates-day" }, t("updates.published", day)));
    return [head, ...(body ? notesElements(blocks(body)) : [h("p", {}, t("updates.noNotes"))])];
  }

  function offline(why: string): HTMLElement[] {
    const lines = [t("updates.offline"), t("updates.installedVersion", app.version || t("updates.unknown")), t("updates.offlineHint"), why];
    return lines.map((line) => h("p", {}, line));
  }

  function sync(): void {
    tabs.show(names[mode], Object.values(names));
    const id = current();
    showVersions(id);
    if (mode === "mods") show("mods", () => notesElements(blocks(t("log.mods"), true)));
    else showRelease(id);
  }

  if (mode === "release") void open(mode);
  return { element, sync };
}
