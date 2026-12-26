// Select-PagefileDrive: which drive gets the 32 GB page file. The rest is a job of the backend.
import type { App } from "../../app.ts";
import { combo } from "../../controls/combo.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h, newId } from "../../dom.ts";
import { note } from "../../pages/parts.ts";
import { t } from "../../state/i18n.ts";
import { driveText, type Drive } from "./drives.ts";

export async function openPageFile(app: App): Promise<void> {
  const drives = await app.run<Drive[]>("hardware.drives");
  if (!drives?.length) return;
  const texts = drives.map(driveText);
  let picked = Math.max(0, drives.findIndex((drive) => drive.windows));
  const label = newId("label");
  const about = note(t("page.note"));
  about.id = newId("hint");
  const list = combo({
    key: "",
    choices: texts,
    labelledBy: label,
    describedBy: about.id,
    pick: (choice) => {
      picked = texts.indexOf(choice);
      list.show(choice, texts);
    },
  });
  list.show(texts[picked]!, texts);
  const body = h("div", { class: "hardware-drive" }, h("span", { attrs: { id: label } }, t("hardware.drive")), list.element, about);
  const buttons = [{ text: t("page.cancel") }, { text: t("ui.pageBtn"), look: "accent" as const }];
  if ((await openDialog({ title: t("page.title"), width: 480, body, buttons })) === 1) await app.job("hardware.pageFile", drives[picked]!.id);
}
