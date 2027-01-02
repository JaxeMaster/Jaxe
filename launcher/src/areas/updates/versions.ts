// Switch Version: the releases on GitHub, to install or to go back to. Show-ReleaseSelector in release/jaxe.ps1.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { item, itemList, note } from "../../pages/parts.ts";
import { languageTag, say, t } from "../../state/i18n.ts";
import type { ReleaseItem } from "./facts.ts";

const size = (bytes: number) => (bytes / 1048576).toLocaleString(languageTag(), { minimumFractionDigits: 1, maximumFractionDigits: 1 });

/** Resolves once the picked release is installed, was refused, or none was picked. */
export async function openVersions(app: App): Promise<void> {
  const stop = new AbortController();
  let chosen: string | undefined;
  const pick = (id: string) => {
    chosen = id;
    stop.abort();
  };

  const entry = ({ id, day, size: bytes, age }: ReleaseItem, first: boolean) => {
    const name = `v${id}`;
    const action = t({ same: "release.installed", older: "release.rollback", newer: "release.install" }[age]);
    const notes = button({ text: t("release.notes"), look: "ghost", click: () => void app.run("updates.open", id) });
    const switchTo = button({ text: action, look: first && age === "newer" ? "accent" : "normal", class: "updates-switch", click: () => pick(id) });
    switchTo.disabled = age === "same";
    for (const [element, text] of [[notes, t("release.notes")], [switchTo, action]] as const) element.setAttribute("aria-label", `${text}, ${name}`);
    return item({ title: name, text: `${day}   /   ${size(bytes)} MiB`, end: [notes, switchTo] });
  };

  const state = h("div", { class: "updates-state", attrs: { role: "status" } });
  const entries = h("div", { class: "updates-list", attrs: { tabindex: -1 } });
  const older = button({ text: t("release.older"), click: () => void app.run("updates.releases", "older") });
  const again = button({ text: t("app.retry"), click: () => void app.run("updates.releases", "new") });
  const scroll = h("div", { class: "updates-scroll" }, entries, h("div", { class: "updates-more" }, older, again));
  const body = h("div", { class: "updates-versions" }, h("p", { class: "guide-note" }, t("release.info", app.version || "–")), state, scroll);
  let drawn = "";

  const draw = () => {
    const { list = [], more = false, loading = true, error } = app.facts.known.releases ?? {};
    if (error) state.replaceChildren(note(say(error), "warn"));
    else if (loading) state.replaceChildren(note(t("updates.loading")));
    else state.replaceChildren(...(list.length ? [] : [note(t("release.empty"))]));
    older.hidden = !more;
    older.disabled = again.disabled = loading;
    again.hidden = !error;
    const next = JSON.stringify(list);
    if (next === drawn) return;
    drawn = next;
    const hadFocus = entries.contains(document.activeElement);
    entries.replaceChildren(itemList(...list.map((release, i) => entry(release, i === 0))));
    if (hadFocus) entries.focus();
  };
  const end = app.facts.subscribe((name) => name === "releases" && draw());
  draw();
  void app.run("updates.releases", "new");
  await openDialog({ title: t("release.title"), width: 620, height: 560, body, buttons: [{ text: t("ui.close"), first: true }], signal: stop.signal });
  end();
  if (chosen !== undefined) await app.job("updates.install", chosen);
}
