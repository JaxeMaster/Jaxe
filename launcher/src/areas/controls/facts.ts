// The Rust side is src-tauri/src/controls.

export type PadLayout = "auto" | "xbox" | "playstation";

export interface Pad {
  layout: PadLayout;
  /** Percent. */
  vibration: number;
  deadZone: number;
  /** For each button of schema/controls.json, which one on the controller presses it. */
  buttons: string[];
}

export interface GameControls {
  /** The file cannot be read now. */
  unreadable: boolean;
  /** The keys of each control by their names in the file. */
  keys: Readonly<Record<string, readonly string[]>>;
  /** What keys the file has only a number for have printed on them. */
  printed: Readonly<Record<string, string>>;
  /** Lines the game does not take. It then uses its standard keys for everything. */
  problems: readonly { line: number; text: string }[];
  /** Saved in a format the game does not read. */
  encoding: boolean;
  enabled: boolean;
  sensitivity: number;
  invertY: boolean;
  autoCenter: "auto" | "on" | "off";
  menuMouse: boolean;
  /** Null while no game is chosen. */
  pad: Pad | null;
}

declare module "../../state/facts.ts" {
  interface Facts {
    controls: GameControls;
  }
}
