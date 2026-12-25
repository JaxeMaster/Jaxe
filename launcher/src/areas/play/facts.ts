// The Rust side is src-tauri/src/play.

export interface GameFolder {
  /** `none`: no folder is saved and none was found beside the launcher. `missing`: the game cannot be read in it. */
  state: "ok" | "none" | "missing";
  path: string;
  exe: string;
  /** The title ID. */
  id: string;
}

export type Series = "RX 9000" | "RX 7000" | "RX 6000" | "Other";

export interface PlayProfile {
  /** The card in use. "Auto" in jaxe.ini follows the PC. */
  picked: Series;
  /** The one for this PC, null when its graphics card is unknown. */
  own: Series | null;
  /** The card "Other" stands for this PC's RX 400 or 500: picking it saves "Auto". */
  polaris: boolean;
  /** The profile gives this PC lighter detail. */
  low: boolean;
  /** It has less than 10 GB of video memory. */
  small: boolean;
}

/** Bytes. */
export interface CacheSizes {
  shaders: number;
  pipelines: number;
  dstorage: number;
  other: number;
}

export interface PlayStatus {
  /** False while the cache is being measured. */
  measured: boolean;
  /** Null when it is not known. */
  cache: CacheSizes | null;
  /** Active files in mods\ and active scripts of the mod menu. */
  dll: number;
  luau: number;
  modsOff: boolean;
  menuOff: boolean;
  /** The save profile in use, null for the default one. */
  saves: string | null;
}

/** One of the five saved setups. */
export interface Setup {
  full: boolean;
  name: string | null;
  /** Local time, "2026-12-24T18:30:00". */
  saved: string | null;
  profile: string;
}

export interface Session {
  /** Local time, "2026-12-24T18:30:00". */
  when: string;
  minutes: number;
  avg: number;
  /** Null without enough busy places. */
  busy: number | null;
  freezes: number;
  /** Frames of 100 ms and more. Null from an engine that does not count them. */
  hitches: number | null;
}

declare module "../../state/facts.ts" {
  interface Facts {
    gameFolder: GameFolder;
    playProfile: PlayProfile;
    playStatus: PlayStatus;
    setups: Setup[];
    lastSession: { session: Session | null };
  }
}
