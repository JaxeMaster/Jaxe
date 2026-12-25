// The Rust side is src-tauri/src/fixes: list.rs and flicker.rs.

/** What the card of a fix shows. */
export interface FixRow {
  key: string;
  /** unavailable: not for this card or engine. auto: on without the player's doing. */
  state: "unavailable" | "auto" | "on" | "off";
  /** The next start has it. */
  on: boolean;
  /** What the main button does. */
  act: "apply" | "disable" | null;
  /** Something of it is saved and can be taken out. */
  reset: boolean;
  /** Its card has no use on this PC. */
  hidden: boolean;
  /** Switches of the player's own it overrides. */
  ignored: string[];
}

export interface Fixes {
  rows: FixRow[];
  /** The number at the page's name. */
  applied: number;
}

export type FlickerMode = "Auto" | "Off" | "Aggressive";
export type FlickerAct = "try" | "keep" | "cancel" | "undo";

export interface Flicker {
  mode: FlickerMode;
  /** The setup the test is for, when there is one. */
  generation: string | null;
  console: string | null;
  /** The ends of two text keys: shadow.<state> and shadow.<action>. */
  state: string;
  action: string | null;
  acts: FlickerAct[];
  /** Which test is shown. Goes back with the player's choice, so that it cannot meet another one. */
  key: string | null;
  /** The last game gave a reason to look here: see flickerTip. */
  news: boolean;
}

declare module "../../state/facts.ts" {
  interface Facts {
    fixes: Fixes;
    /** Only with a Radeon card. */
    flicker: Flicker;
  }
}
