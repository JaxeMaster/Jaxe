// What the parts of the window share.
import type { Item } from "./bridge/index.ts";
import type { Settings } from "./state/settings.ts";
import type { Changes } from "./state/values.ts";

export interface App {
  settings: Settings;
  version: string;
  /** The older engine for RX 6000 cards is installed. */
  rx6000: boolean;
  preview: boolean;
  toast(text: string, glyph?: string): void;
  edit(changes: Changes): void;
  /** Opens a page by its key and leaves the search. */
  show(page: string): void;
  /** Shows a setting's help beside the page. */
  describe(key: string): void;
  /** Opens something outside the window. Says so when it cannot. */
  open(item: Item): void;
}
