// The Rust side is src-tauri/src/mcp.

/** What an assistant may do. Each includes the ones before it. */
export type Level = "Read" | "Settings" | "Play";

/** A coding assistant, and whether the launcher is on its list of servers. */
export interface Client {
  id: "claude" | "codex";
  /**
   * `missing`: it is not on this PC. `free`: nothing is added. `moved`: added, but not for this launcher as it is now.
   * `other`: somebody else's server has the name.
   */
  state: "missing" | "free" | "added" | "moved" | "other" | "unreadable";
  /** What the added entry allows. */
  level: Level | null;
  /** The name of the file with its list. */
  file: string;
}

declare module "../../state/facts.ts" {
  interface Facts {
    /** `program`: this launcher, for an entry made by hand. Empty when its path cannot be written down as text. */
    mcp: { clients: Client[]; program: string };
  }
}
