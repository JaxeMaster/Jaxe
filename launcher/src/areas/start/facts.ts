// The Rust side is src-tauri/src/start.

export interface Game {
  /** Whether the game folder is chosen and has the game. */
  folder: "ok" | "none" | "missing";
  running: boolean;
  /** When it started, in milliseconds since 1970. */
  since: number | null;
}

declare module "../../state/facts.ts" {
  interface Facts {
    game: Game;
  }
}
