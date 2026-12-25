// The Rust side is src-tauri/src/shaders.

export interface Shaders {
  /** The next launch uses the older engine for RX 6000 cards. */
  rx6000: boolean;
}

declare module "../../state/facts.ts" {
  interface Facts {
    shaders: Shaders;
  }
}
