// What one area of the launcher adds to the window: cards on pages, whole pages, tools.
import type { App } from "../app.ts";
import type { View } from "../pages/row.ts";
import type { Card } from "../state/entries.ts";

export interface Tool {
  /** Runs on a click. The card is off until it is done. */
  run(app: App): unknown;
  /** Why it cannot run now, a text to show instead of running it. */
  blocked?(app: App): string | undefined;
}

/** A setting's row can have something beside or under it, such as a button that installs what it needs. */
export type Extra = (app: App) => View;

export interface Area {
  /** Pages without settings, by key: Play, Changelog, Fixes. The heading above is drawn already. */
  pages?: Record<string, (app: App) => View>;
  /** The cards of such a page that match a search, by its key. */
  cards?: Record<string, (app: App, cards: readonly Card[]) => View>;
  /** Cards above the settings of a page, by its key. */
  above?: Record<string, readonly Extra[]>;
  /** Cards under a section of settings, by its page's key and its title in schema/settings.json: `Neural/Quick setup`. */
  below?: Record<string, readonly Extra[]>;
  /** Buttons in a page's heading, by its key. */
  actions?: Record<string, (app: App) => HTMLElement[]>;
  /** Something under a row, by the setting's key. */
  under?: Record<string, Extra>;
  /** Tools, by their names in schema/settings.json. */
  tools?: Record<string, Tool>;
  /** The number at a page's name in the sidebar with what it counts, by the page's key. Settings pages have their own. */
  badges?: Record<string, (app: App) => { count: number; text: string }>;
  /** Runs once the window is built, again for another language. What it starts ends with `signal`. */
  start?(app: App, signal: AbortSignal): void;
}
