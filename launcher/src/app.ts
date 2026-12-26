// What the parts of the window share.
import type { Item } from "./bridge/index.ts";
import type { FactStore } from "./state/facts.ts";
import type { Jobs } from "./state/jobs.ts";
import type { World } from "./state/rules.ts";
import type { Settings } from "./state/settings.ts";
import type { Changes } from "./state/values.ts";

export interface App {
  settings: Settings;
  facts: FactStore;
  jobs: Jobs;
  version: string;
  preview: boolean;
  /** What the rules of the rows look at. */
  world(): World;
  toast(text: string, glyph?: string): void;
  edit(changes: Changes): void;
  /** Opens a page by its key and leaves the search. */
  show(page: string): void;
  /** Shows a setting's help beside the page. */
  describe(key: string): void;
  /** Opens something outside the window. Says so when it cannot. */
  open(item: Item): void;
  /**
   * Runs an action of the backend, `area.action`, after saving pending edits. Undefined when it was refused, which the
   * player was told.
   */
  run<T = unknown>(name: string, input?: unknown): Promise<T | undefined>;
  /** Runs an action that starts a job, and waits for its end. Whether it did what it should. */
  job(name: string, input?: unknown): Promise<boolean>;
  /** Asks the running job to stop, like Cancel in the dock. */
  cancel(): void;
  /** Runs a tool by its name in schema/settings.json. */
  tool(name: string): void;
}
