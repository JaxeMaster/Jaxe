// The Rust side is src-tauri/src/launch.

/** The next launch with the settings as they are. */
export interface Launch {
  /** In English, as the log has it: "what | how". */
  summary: string;
}

declare module "../../state/facts.ts" {
  interface Facts {
    launch: Launch;
  }
}
