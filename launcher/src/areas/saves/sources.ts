// Show-SavePicker: the saves of other launchers, or the backups, to choose from.
import type { App } from "../../app.ts";
import { openDialog, type DialogButton } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { chip, note } from "../../pages/parts.ts";
import { languageTag, say, t, type Text } from "../../state/i18n.ts";

/** A story slot. `about` is what its save says about itself, and null when that cannot be read. */
export interface StorySlot {
  slot: string;
  about: {
    /** The title of the game's load menu, from the save's file: only ever shown as text. */
    title: string;
    /** Completion, 0 to 100. */
    percent: number;
    saved: string;
    autosave: boolean;
  } | null;
}

/** What `saves.sources` answers. */
export interface Sources {
  list: number;
  items: {
    /** A launcher's name, or a text for a kind of backup. */
    name: string | Text;
    date: string;
    slots: string;
    story: StorySlot[];
    path: string;
  }[];
}

/** One line for each story slot. Without a save that says what it is, the names of the slots as `jaxe.ps1` lists them. */
export function slotLines({ slots, story }: Pick<Sources["items"][number], "slots" | "story">): HTMLElement {
  if (!story.some(({ about }) => about)) return h("span", { class: "saves-slots" }, `${t("save.slots")}  ${slots}`);
  const share = new Intl.NumberFormat(languageTag(), { style: "percent", maximumFractionDigits: 1 });
  const lines = story.map(({ slot, about }) =>
    h(
      "span",
      { class: "saves-save" },
      h("span", { class: "saves-title" }, about ? about.title : slot, about?.autosave && chip(t("saves.autosave"))),
      about && h("span", { class: "saves-about" }, `${t("saves.complete", share.format(about.percent / 100))} · ${about.saved}`),
    ),
  );
  return h("span", { class: "saves-story" }, ...lines);
}

export async function openSources(app: App, restore: boolean): Promise<void> {
  const found = await app.run<Sources>("saves.sources", { restore });
  if (!found) return;
  const picked = new AbortController();
  let item: number | undefined;
  const cards = found.items.map(({ name, date, path, ...saves }, i) =>
    h(
      "button",
      { class: "card saves-source", attrs: { type: "button" }, onclick: () => ((item = i), picked.abort()) },
      h("span", { class: "saves-head" }, h("strong", {}, typeof name === "string" ? name : say(name)), h("span", { class: "saves-date" }, date)),
      slotLines(saves),
      h("span", { class: "saves-path" }, path),
    ),
  );
  const empty = note(t(restore ? "save.noBackup" : "save.noSaves"));
  const browse: DialogButton[] = restore ? [] : [{ text: t("save.browse") }];
  const pressed = await openDialog({
    title: t(restore ? "save.restore" : "save.import"),
    width: 680,
    height: 460,
    body: h("div", { class: "saves-sources" }, ...(cards.length ? cards : [empty])),
    signal: picked.signal,
    buttons: [...browse, { text: t("fb.cancel") }],
  });
  if (item !== undefined) await app.job("saves.import", { list: found.list, item });
  else if (!restore && pressed === 0) await app.job("saves.browse");
}
