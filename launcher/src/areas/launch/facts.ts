// The Rust side is src-tauri/src/launch.

/** The next launch with the settings as they are. */
export interface Launch {
  /** In English, as the log has it: "what  |  how". */
  summary: string;
  /** What the launcher sets with every choice at its default, by the switches of the guide. One it leaves out is missing. */
  stock: Readonly<Record<string, string>>;
  /** The same with the choices as they are. */
  active: Readonly<Record<string, string>>;
  /** The switches of the guide that are about this graphics card. */
  hardware: readonly string[];
  /** What the choice "Profile" stands for now, whatever is picked. */
  profile: {
    /** The console that runs: "Series X". */
    console: string;
    /**
     * By the row's key, one of its choices. "console": the game keeps its own value for that console. "monitor": a scale
     * that fits the monitor.
     */
    values: Readonly<Record<string, string>>;
  };
}

declare module "../../state/facts.ts" {
  interface Facts {
    launch: Launch;
  }
}
