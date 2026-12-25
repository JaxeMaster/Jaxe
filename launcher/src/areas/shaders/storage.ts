// Cache Storage: what each part of the cache holds, and a button that gives one away. Show-CacheInventory.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { item, itemList } from "../../pages/parts.ts";
import { languageTag, t } from "../../state/i18n.ts";

export interface Group {
  id: number;
  name: string;
  bytes: number;
  count: number;
  /** It holds something, and nothing that the engine did not make. */
  safe: boolean;
}

const MIB = 1024 * 1024;

export async function openStorage(app: App): Promise<void> {
  const groups = await app.run<Group[]>("shaders.inventory");
  if (!groups) return;
  if (!groups.length) return app.toast(t("shaders.noGroups"), "E946");

  const done = new AbortController();
  const recycle = async (id: number) => {
    if (await app.job("shaders.recycle", { group: id })) done.abort();
  };
  const entry = ({ id, name, bytes, count, safe }: Group) => {
    const number = (value: number, digits: number) => value.toLocaleString(languageTag(), { minimumFractionDigits: digits, maximumFractionDigits: digits });
    const size = t("shaders.groupSize", number(bytes / MIB, 1), number(count, 0));
    const give = button({ text: t("shaders.toBin"), click: () => void recycle(id) });
    give.setAttribute("aria-label", t("shaders.groupToBin", name));
    return item({ glyph: "EDA2", title: name, text: safe ? size : `${size}. ${t("shaders.notOurs")}`, end: [safe && give] });
  };

  await openDialog({
    title: t("tool.Cache Storage"),
    width: 600,
    body: h("div", { class: "shaders-storage" }, h("p", { class: "guide-note" }, t("tooldesc.Cache Storage")), itemList(...groups.map(entry))),
    buttons: [{ text: t("ui.close"), look: "accent", first: true }],
    signal: done.signal,
  });
}
