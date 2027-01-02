import type { Text } from "../../state/i18n.ts";
import type { CustomTheme, Look } from "../../theme/theme.ts";

/** A theme of the player's: a file in the themes folder. */
export interface OwnTheme {
  id: string;
  name: string;
  author: string;
  base: string;
  hasCss: boolean;
  /** Of its own, for its picture in the list. */
  accent: string | null;
  bg: string | null;
  /** Why it cannot be used. */
  problem: Text | null;
  /** What of it is not used. */
  notes: Text[];
}

export interface Themes {
  /** Of the built-in themes. The player's own have theirs in their file. */
  look: Look;
  list: OwnTheme[];
  /** The one that is on. During a trial that is still the one before. */
  active: string | null;
  /** One that could make the window unusable, until the player keeps it. */
  trial: { id: string; number: number; seconds: number } | null;
  /** What to show: of the trial, or of the theme that is on. */
  theme: CustomTheme | null;
}

declare module "../../state/facts.ts" {
  interface Facts {
    themes: Themes;
  }
}
