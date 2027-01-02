// The Rust side is src-tauri/src/launch.

/** The next launch with the settings as they are. */
export interface Launch {
  /** In English, as the log has it: "what  |  how". */
  support?: readonly string[];
  summary: string;
  /** What the launcher sets with every choice at its default, by the switches of the guide. One it leaves out is missing. */
  stock: Readonly<Record<string, string>>;
  /** The same with the choices as they are. */
  active: Readonly<Record<string, string>>;
  /** The switches of the guide that are about this graphics card. */
  hardware: readonly string[];
  /**
   * What the choice "Profile" stands for now, whatever is picked, by the row's key: one of its choices, or a value between
   * them ("75%"). "game": the game keeps its own, and the launcher does not know it.
   */
  profile: Readonly<Record<string, string>>;
}

declare module "../../state/facts.ts" {
  interface Facts {
    launch: Launch;
  }
}
