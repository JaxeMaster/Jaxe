// The backend's part in the preview: each area answers its own actions with sample data. Only loaded without a backend.
import type { Question } from "../bridge/types.ts";
import type { Facts } from "../state/facts.ts";
import type { Text } from "../state/i18n.ts";
import { preview as addons } from "./addons/preview.ts";
import { preview as controls } from "./controls/preview.ts";
import { preview as fixes } from "./fixes/preview.ts";
import { preview as hardware } from "./hardware/preview.ts";
import { preview as launch } from "./launch/preview.ts";
import { preview as mcp } from "./mcp/preview.ts";
import { preview as neural } from "./neural/preview.ts";
import { preview as play } from "./play/preview.ts";
import { preview as reports } from "./reports/preview.ts";
import { preview as saves } from "./saves/preview.ts";
import { preview as shaders } from "./shaders/preview.ts";
import { preview as start } from "./start/preview.ts";
import { preview as themes } from "./themes/preview.ts";
import { preview as transfer } from "./transfer/preview.ts";
import { preview as tune } from "./tune/preview.ts";
import { preview as updates } from "./updates/preview.ts";

/** A job of the preview: what src-tauri/src/ui.rs offers. */
export interface Stage {
  step(text: Text, part?: number): void;
  ask(question: Question): Promise<number | null>;
  /** Waits. Throws when the player cancels. */
  pause(milliseconds: number): Promise<void>;
  /** Ends the job as `Stop::Cancelled` does: the player said no. */
  cancel(): never;
}

export interface World {
  /** The sample settings. */
  values: Readonly<Record<string, string>>;
  /** Changes settings as the backend would. */
  change(changes: Record<string, string>): void;
  fact<K extends keyof Facts>(name: K, value: Facts[K]): void;
  /** Starts a job and returns its number. What `work` returns is shown at its end. */
  job(name: string, work: (stage: Stage) => Promise<Text | void>): number;
}

export interface PreviewArea {
  /** What is known when the window opens. */
  facts?: Partial<Facts>;
  /** By name without the area. A thrown Refusal is one. */
  actions?: Record<string, (input: never, world: World) => unknown>;
  /** After a change of the settings. */
  refresh?(world: World): void;
}

export const previews: Readonly<Record<string, PreviewArea>> = { hardware, launch, start, play, fixes, addons, neural, saves, shaders, transfer, controls, updates, tune, reports, themes, mcp };
