// The Rust side is src-tauri/src/addons.
import type { Text } from "../../state/i18n.ts";

export interface KnownMod {
  key: string;
  /** Empty when it is not installed. */
  version: string;
  /** There is something of it to delete, also when that is not all of it. */
  there: boolean;
  /** Why it stays out of the game although it is on. */
  out: Text | null;
}

/** A `.dll` or `.asi` that the engine would load. */
export interface LoadedMod {
  name: string;
  size: number;
  /** From its version resource, empty when it has none. */
  version: string;
  product: string;
  sha256: string;
}

/** What adding a file as a mod would do. */
export interface AddPlan {
  /** Names this look at the file towards the backend. */
  id: number;
  /** The name of the file that was picked, its bytes and its SHA-256. */
  source: string;
  size: number;
  sha256: string;
  mods: LoadedMod[];
  /** What else would be at the top of the mods folder, a folder with `\` at its end. */
  with: string[];
  /** All that would be put into the mods folder. */
  files: number;
  bytes: number;
  /** Files that are there now. */
  replaces: string[];
  /** Mods here that another added mod came with too, each with that mod. */
  shared: [name: string, owner: string][];
  /** Mods of the same name in the other folders, which the engine then leaves out. */
  shadows: string[];
  /** Mods that Mod Order has turned off. */
  off: string[];
}

export interface Addons {
  /** The key that opens VISE's menu. The player can pick another one inside it. */
  menuKey: string;
  /** The community mods. */
  mods: KnownMod[];
  /** The file the player may add as a mod, once the backend has looked at it. */
  adding: AddPlan | null;
}

/** Files over the window, by what dropping them does: looks at a mod, or nothing and why. */
export interface Drag {
  what: "mod" | "several" | "other" | "busy";
  /** They were let go, and nothing came of it. */
  dropped: boolean;
}

declare module "../../state/facts.ts" {
  interface Facts {
    addons: Addons;
    drag: Drag | null;
  }
}
