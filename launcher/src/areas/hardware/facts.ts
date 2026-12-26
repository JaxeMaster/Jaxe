// The Rust side is src-tauri/src/hardware.
import type { Text } from "../../state/i18n.ts";

/** What the automatic settings go by: with Classic what Windows said, with Updated also what the engine found. */
export interface Hardware {
  gpu: string;
  generation: "RDNA4" | "RDNA3.5" | "RDNA3" | "RDNA2" | "Polaris" | "Other";
  isAmd: boolean;
  driver: string;
  /** Gigabytes; 0 when unknown. */
  vramGb: number;
  /** Set when `vramGb` is only Windows' reading that ends at 4 GB. */
  classicVramGb: number | null;
  ramGb: number;
  /** A text key. */
  ramNotice: string | null;
  threads: number;
  cpu: string;
}

/** What the engine's GPU check found, in words. */
export interface Rebar {
  state: "full" | "partial" | "limited" | "shared" | "nonlocal" | "likely" | "unknown";
  label: Text;
  tone: "good" | "warn" | "plain";
  /** All readings. */
  tip: Text[];
  notice: Text[];
  firmware: Text | null;
  oldDriver: boolean;
  uploads: Text;
  uploadsWarn: boolean;
  action: Text;
  meaning: Text;
  /** The name of the guide that the action `hardware.open` opens. */
  guide: Text;
  hasDrivers: boolean;
}

/** The engine these settings start. */
export interface Engine {
  /** It is the older one for RX 6000 cards. */
  old: boolean;
  /** Its file knows the lens effects, and the lens flare setting. */
  lens: boolean;
  flare: boolean;
}

declare module "../../state/facts.ts" {
  interface Facts {
    hardware: Hardware;
    /** Missing while the check runs. */
    rebar: Rebar;
    /** The primary screen, in real pixels. */
    screen: { width: number; height: number };
    engine: Engine;
  }
}
