// The Rust side is src-tauri/src/addons.
import type { Text } from "../../state/i18n.ts";

export interface KnownMod {
  key: string;
  /** Empty when it is not installed. */
  version: string;
  /** Why it stays out of the game although it is on. */
  out: Text | null;
}

export interface Addons {
  /** The key that opens VISE's menu. The player can pick another one inside it. */
  menuKey: string;
  /** The community mods. */
  mods: KnownMod[];
}

declare module "../../state/facts.ts" {
  interface Facts {
    addons: Addons;
  }
}
