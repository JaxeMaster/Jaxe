import type { Text } from "../state/i18n.ts";
import type { Snapshot } from "../state/settings.ts";
import type { Changes } from "../state/values.ts";

export interface Boot {
  /** The installed jaxe version, empty when unknown. */
  version: string;
  /** The older engine for RX 6000 cards is installed. */
  rx6000: boolean;
  /** Null when no install was found. */
  settings: Snapshot | null;
  /** What the backend already knows, by name. */
  facts: Record<string, unknown>;
}

/** What Rust opens for the window: it only gets these names. */
export type Item = "community" | "bindings";

export interface Question {
  /** A listing has a title and one text of many lines, to read and agree to. */
  kind: "info" | "question" | "warning" | "error" | "listing";
  /** Paragraphs. */
  lines: Text[];
  /** The first is the one Enter presses. */
  buttons: Text[];
}

/** What a longer job in the backend tells. There is one at a time. */
export type JobNews =
  | { type: "started"; id: number; name: string }
  | { type: "step"; id: number; text: Text; part: number | null }
  | { type: "question"; id: number; number: number; question: Question }
  | { type: "toast"; glyph: string; text: Text }
  | { type: "ended"; id: number; name: string; outcome: "done" | "cancelled" | "failed"; lines: Text[]; text: Text | null };

/** Why an action was not done. */
export type Refusal = { kind: "busy" | "unknown" } | { kind: "failed"; lines: Text[] };

/** The part of the launcher outside the window. */
export interface Bridge {
  readonly preview: boolean;
  boot(): Promise<Boot>;
  /** Rejects with a SaveError. */
  save(changes: Changes): Promise<Snapshot>;
  /** Rejects with "missing" or "failed". */
  open(item: Item): Promise<void>;
  /** Runs an action, `area.action`. Rejects with a Refusal. */
  run(name: string, input: unknown): Promise<unknown>;
  /** The button pressed in a question of a job, null when it was closed. */
  answer(job: number, number: number, button: number | null): void;
  /** Stops the job. */
  cancel(): void;
  /** Changes to jaxe.ini other than by this window. */
  onSettings(listener: (snapshot: Snapshot) => void): Promise<void>;
  onFact(listener: (name: string, value: unknown) => void): Promise<void>;
  onJob(listener: (news: JobNews) => void): Promise<void>;
}

/** The window around the page. */
export interface Frame {
  /** False in a browser, where the window buttons have nothing to act on. */
  readonly native: boolean;
  minimize(): void;
  toggleMaximize(): void;
  close(): void;
  onMaximized(listener: (maximized: boolean) => void, signal: AbortSignal): void;
  /** Asked before the window closes. */
  onClose(mayClose: () => Promise<boolean>): void;
  /** Width in logical pixels, whatever the zoom. */
  width(): Promise<number>;
  zoom(factor: number): void;
}
