// Show-SavePicker: the saves of other launchers, or the backups, to choose from.
import type { App } from "../../app.ts";
import { openDialog, type DialogButton } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { note } from "../../pages/parts.ts";
import { say, t, type Text } from "../../state/i18n.ts";

/** What `saves.sources` answers. */
export interface Sources {
  list: number;
  items: {
    /** A launcher's name, or a text for a kind of backup. */
    name: string | Text;
    date: string;
    slots: string;
    path: string;
  }[];
}

export async function openSources(app: App, restore: boolean): Promise<void> {
  const found = await app.run<Sources>("saves.sources", { restore });
  if (!found) return;
  const picked = new AbortController();
  let item: number | undefined;
  const cards = found.items.map(({ name, date, slots, path }, i) =>
    h(
      "button",
      { class: "card saves-source", attrs: { type: "button" }, onclick: () => ((item = i), picked.abort()) },
      h("span", { class: "saves-head" }, h("strong", {}, typeof name === "string" ? name : say(name)), h("span", { class: "saves-date" }, date)),
      h("span", { class: "saves-slots" }, `${t("save.slots")}  ${slots}`),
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
