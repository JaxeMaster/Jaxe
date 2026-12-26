// The Rust side is refresh() in src-tauri/src/reports/mod.rs. The tester's key is not here and never will be.

export interface Tester {
  loggedIn: boolean;
  /** Nobody is logged in, but a key is there that an earlier launcher took. */
  earlier: boolean;
  /** The Fluxer tag, when it is known. */
  name: string | null;
}

declare module "../../state/facts.ts" {
  interface Facts {
    tester: Tester;
  }
}
