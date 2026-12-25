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

/** A mod file in one of the folders. */
export interface InstalledMod {
  /** Names it towards the backend for as long as the launcher is open. */
  id: number;
  name: string;
  /** The mods folder of the install, `bin\mods`, or the one that all installs share. */
  folder: "mods" | "bin" | "shared";
  size: number;
  /** Empty when the file does not say. */
  version: string;
  product: string;
  /** Null: it has no switch here, `why` says why. */
  on: boolean | null;
  /** Also why the game does not load it although it is on. */
  why: Text | null;
  /** The next start loads it, as far as the files say. */
  loads: boolean;
  /** The player's own, so it can be deleted here. */
  own: boolean;
}

export interface Addons {
  /** The key that opens VISE's menu. The player can pick another one inside it. */
  menuKey: string;
  /** The community mods. */
  mods: KnownMod[];
  /** The file the player may add as a mod, once the backend has looked at it. */
  adding: AddPlan | null;
  installed: {
    mods: InstalledMod[];
    /** `mods\order.ini` cannot be used, and why: the switches do not work then. */
    broken: Text[] | null;
    /** With `broken`: the game loads no mod at all then. */
    stops: boolean;
  };
  /** The ids of those in schema/discover.json that are there. */
  found: string[];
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
