// What the launcher knows about its settings. schema/settings.json is made from release/jaxe.ps1 by `pnpm sync`.
// The Rust side reads the same file.
import settings from "../../schema/settings.json" with { type: "json" };

export type Kind = "toggle" | "seg" | "combo" | "slider" | "swatch" | "text";

export interface Row {
  key: string;
  kind: Kind;
  /** The value "Back to default" gives. */
  base: string;
  choices: readonly string[];
}

export interface Section {
  title: string;
  rows: readonly Row[];
}

export interface Page {
  key: string;
  icon: string;
  settings: boolean;
  /** The sidebar heading above this page, a text key. */
  heading?: string;
  sections: readonly Section[];
}

export interface Theme {
  name: string;
  colors: Record<string, string>;
}

interface Schema {
  defaults: [string, string][];
  ultrawide: string[];
  themes: Theme[];
  languages: { name: string; label: string; code: string }[];
  pages: Page[];
  tools: { group: string; icon: string; name: string }[];
  /** A fix sets switches (name, value) or settings (key, value with the fix, value without it). */
  fixes: { key: string; icon: string; switches: [string, string][]; settings: [string, string, string][] }[];
  keybinds: { title: string; keyWidth: number; keys: [string, string][] }[];
  /** `generations`: the graphics cards for which the guide lists the switch, missing when it is for all. */
  switches: { name: string; example: string; unset: string; generations?: string[] }[];
}

export const schema = settings as unknown as Schema;
export const defaults: Readonly<Record<string, string>> = Object.fromEntries(schema.defaults);

export interface Placed {
  row: Row;
  section: Section;
  page: Page;
}

/** Every setting with a row, by key, in display order. */
export const rows: ReadonlyMap<string, Placed> = new Map(
  schema.pages.flatMap((page) => page.sections.flatMap((section) => section.rows.map((row) => [row.key, { row, section, page }] as const))),
);
