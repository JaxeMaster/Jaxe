import type { Snapshot } from "../state/settings.ts";
import type { Changes } from "../state/values.ts";

export interface Boot {
  /** The installed jaxe version, empty when unknown. */
  version: string;
  /** The older engine for RX 6000 cards is installed. */
  rx6000: boolean;
  /** Null when no install was found. */
  settings: Snapshot | null;
}

/** What Rust opens for the window: it only gets these names. */
export type Item = "community" | "bindings";

/** The part of the launcher outside the window. */
export interface Bridge {
  readonly preview: boolean;
  boot(): Promise<Boot>;
  /** Rejects with a SaveError. */
  save(changes: Changes): Promise<Snapshot>;
  /** Rejects with "missing" or "failed". */
  open(item: Item): Promise<void>;
  /** Changes to jaxe.ini by other programs. */
  onSettings(listener: (snapshot: Snapshot) => void): Promise<void>;
}

/** The window around the page. */
export interface Frame {
  /** False in a browser, where the window buttons have nothing to act on. */
  readonly native: boolean;
  minimize(): void;
  toggleMaximize(): void;
  close(): void;
  onMaximized(listener: (maximized: boolean) => void): void;
  /** Asked before the window closes. */
  onClose(mayClose: () => Promise<boolean>): void;
  /** Width in logical pixels, whatever the zoom. */
  width(): Promise<number>;
  zoom(factor: number): void;
}
