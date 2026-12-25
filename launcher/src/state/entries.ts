// What the search looks through: every setting, tool and fix with its texts, in the language of now.
import raw from "../../schema/controls.json" with { type: "json" };
import { has, helpParagraphs, t } from "./i18n.ts";
import { rows, schema } from "./schema.ts";
import type { Entry } from "./search.ts";

const controls = raw.controls as [string, string[]][];

export interface Card {
  /** The page it belongs to. */
  page: "Tools" | "Fixes" | "Controls";
  id: string;
  group: string;
  glyph: string;
  name: string;
  text: string;
}

/** Tools that became something else than in the PowerShell launcher: the keys of their name and text. */
const renamed: Record<string, readonly [name: string, text: string]> = {
  "Tester Key": ["reports.testerLogin", "reports.testerAbout"],
};

/** The tools, the fixes and the actions of the game that have keys. */
export function allCards(): Card[] {
  return [
    ...schema.tools.map(({ group, icon: glyph, name }): Card => ({
      page: "Tools",
      id: `Tools/${name}`,
      group: has(`sec.${group}`) ? t(`sec.${group}`) : group,
      glyph,
      name: t(renamed[name]?.[0] ?? `tool.${name}`),
      text: t(renamed[name]?.[1] ?? `tooldesc.${name}`),
    })),
    ...schema.fixes.map(({ key, icon: glyph }): Card => ({ page: "Fixes", id: `Fixes/${key}`, group: "", glyph, name: t(`fix.${key}.title`), text: t(`fix.${key}.desc`) })),
    ...controls.map(([key]): Card => ({ page: "Controls", id: `Controls/${key}`, group: t("controls.title"), glyph: "", name: t(`controls.act.${key}`), text: has(`controls.act.${key}.about`) ? t(`controls.act.${key}.about`) : "" })),
  ];
}

/** Words a player may type that are in no name or help text, from the PowerShell launcher's search. */
const extra: Record<string, string> = {
  Controls: "keybinds bindings rebind remap keys buttons",
  Theme: "look redline legacy",
  LensEffects: "starburst streaks ghosts bloom flare glare precision exposure",
  AmdNrQuickNr: "dlss 5 dlss5 mochi amd-nr",
};

/** One entry per setting, by its key, then one per card, by its id. */
export function searchEntries(cards: readonly Card[]): Entry[] {
  return [
    ...[...rows].map(([key, { section }]) => ({
      id: key,
      name: t(`lbl.${key}`),
      text: [...helpParagraphs(key), t(`sec.${section.title}`), extra[key] ?? ""].join(" "),
    })),
    ...cards.map(({ id, name, text, group }) => ({ id, name, text: `${text} ${group}` })),
  ];
}
