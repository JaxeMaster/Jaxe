// The Rust side is src-tauri/src/updates.
import type { Text } from "../../state/i18n.ts";

export interface ReleaseItem {
  /** The version number, by which the backend is asked for more. */
  id: string;
  /** yyyy-MM-dd */
  day: string;
  /** Of the package, in bytes. */
  size: number;
  /** Against the installed version. */
  age: "same" | "newer" | "older";
}

export interface Releases {
  loading: boolean;
  error: Text | null;
  /** GitHub has older ones. */
  more: boolean;
  /** The file with notes that came with the install. */
  local: string | null;
  /** The newest first. What is known stays while more is loaded. */
  list: ReleaseItem[];
}

export interface Notes {
  title: string;
  day: string | null;
  /** Markdown from the internet. */
  text: string;
}

declare module "../../state/facts.ts" {
  interface Facts {
    releases: Releases;
  }
}
