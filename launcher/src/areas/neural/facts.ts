// The Rust side is src-tauri/src/neural.

export type PackageId = "suite" | "mochi" | "launcher" | "xess" | "anr";

export interface Package {
  installed: boolean;
  /** What is installed. Empty for files without a receipt. */
  version: string;
  /** What a download gets. */
  newest: string;
}

export type Packages = Readonly<Record<PackageId, Package>>;

declare module "../../state/facts.ts" {
  interface Facts {
    neural: Packages;
  }
}
