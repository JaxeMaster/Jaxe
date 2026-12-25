// Show-DeleteMod: the files that the engine or a mod host loads, and a button that moves one to the Recycle Bin.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { item, itemList } from "../../pages/parts.ts";
import { showQuestion } from "../../shell/jobs.ts";
import { t } from "../../state/i18n.ts";

export async function openDeleteMod(app: App): Promise<void> {
  // The backend knows a file by its place in this list.
  const files = await app.run<string[]>("addons.files");
  if (!files) return;
  if (!files.length) {
    await showQuestion({ kind: "info", lines: [{ key: "msg.noModFiles", args: [] }], buttons: [{ key: "app.ok", args: [] }] });
    return;
  }

  const done = new AbortController();
  const remove = async (id: number) => {
    // It stays open after a No and when the file could not be moved.
    if (await app.job("addons.deleteFile", { id })) done.abort();
  };
  const entry = (path: string, id: number) => {
    const name = path.split(/[\\/]/).at(-1)!;
    const give = button({ text: t("btn.deleteMod"), click: () => void remove(id) });
    give.setAttribute("aria-label", `${t("btn.deleteMod")}: ${path}`);
    return item({ glyph: "E8A5", title: name, text: path, end: [give] });
  };
  await openDialog({
    title: t("tool.Delete Mod"),
    width: 660,
    body: h("div", { class: "addons-files" }, h("p", { class: "guide-note" }, t("tooldesc.Delete Mod")), itemList(...files.map(entry))),
    buttons: [{ text: t("ui.close"), look: "accent", first: true }],
    signal: done.signal,
  });
}
