// The settings as the window has them: what jaxe.ini holds, with the edits that are not in the file yet on top. The
// other launcher and the game may change the file at any time; their changes arrive as snapshots.
import type { Changes, Values } from "./values.ts";

export type FileState = "ready" | "missing" | "unreadable";

/** jaxe.ini at one moment. A later one has a higher serial. */
export interface Snapshot {
  serial: number;
  state: FileState;
  values: Record<string, string>;
  /** The launcher changed it itself, for a tool or a job, which says so on its own. */
  own?: boolean;
}

export type SaveError = "refused" | "missing" | "busy" | "failed";

export interface Update {
  keys: ReadonlySet<string>;
  /** user: edited here. launcher: changed by a tool, or read for the first time. outside: by another program. status: no value changed. */
  from: "user" | "launcher" | "outside" | "status";
}

/** Edits are saved together once the player pauses this long. */
const PAUSE = 200;

export class Settings {
  #saved: Record<string, string>;
  #pending: Changes = {};
  #values: Values;
  #serial: number;
  #writing: Promise<void> | undefined;
  #timer: ReturnType<typeof setTimeout> | undefined;
  #locked = false;
  /** The file has not been read yet, as another program keeps it: the values are the defaults. */
  #unread: boolean;
  #listeners = new Set<(update: Update) => void>();
  readonly #save: (changes: Changes) => Promise<Snapshot>;
  state: FileState | "none";
  /** Why the pending edits are not in the file, until they are. */
  error: SaveError | undefined;

  constructor(start: Snapshot | null, save: (changes: Changes) => Promise<Snapshot>) {
    this.#saved = { ...start?.values };
    this.#values = this.#saved;
    this.#serial = start?.serial ?? 0;
    this.state = start?.state ?? "none";
    this.#unread = this.state === "unreadable";
    this.#save = save;
  }

  get values(): Values {
    return this.#values;
  }

  get editable(): boolean {
    return this.state === "ready" && !this.#locked;
  }

  /** While the game is being started nothing can be edited, so that the start has one set of settings. */
  lock(on: boolean): void {
    if (this.#locked === on) return;
    this.#locked = on;
    this.#publish([], "status");
  }

  subscribe(listener: (update: Update) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  /** Applies an edit at once and saves it after a pause. */
  edit(changes: Changes): void {
    if (!this.editable) return;
    const keys = Object.keys(changes).filter((key) => this.#values[key] !== changes[key]);
    if (!keys.length) return;
    for (const key of keys) this.#pending[key] = changes[key]!;
    this.#publish(keys, "user");
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => void this.flush(), PAUSE);
  }

  /** Saves what is pending. False when it could not be saved. */
  async flush(): Promise<boolean> {
    clearTimeout(this.#timer);
    await (this.#writing ??= this.#drain().finally(() => (this.#writing = undefined)));
    return !Object.keys(this.#pending).length;
  }

  /** The file as it is now, after a change that was not made by an edit here. */
  receive(snapshot: Snapshot): void {
    this.#take(snapshot, {});
  }

  // After the vicity launcher's persistence.ts (GPL-3.0-or-later): an edit stays pending while it is being written, so
  // nothing that arrives meanwhile replaces it, and what was edited again in that time is written once more.
  async #drain(): Promise<void> {
    while (Object.keys(this.#pending).length) {
      const batch = { ...this.#pending };
      let snapshot: Snapshot;
      try {
        snapshot = await this.#save(batch);
      } catch (reason) {
        this.#fail(batch, reason);
        return;
      }
      for (const [key, value] of Object.entries(batch)) if (this.#pending[key] === value) delete this.#pending[key];
      this.error = undefined;
      this.#take(snapshot, batch);
    }
  }

  #fail(batch: Changes, reason: unknown): void {
    this.error = reason === "refused" || reason === "missing" || reason === "busy" ? reason : "failed";
    let dropped: string[] = [];
    if (this.error === "refused" || this.error === "missing") {
      // Trying again would not help: show what the file has.
      dropped = Object.keys(batch);
      this.#pending = {};
      if (this.error === "missing") this.state = "missing";
    }
    this.#publish(dropped, "status");
  }

  #take(snapshot: Snapshot, written: Changes): void {
    // One of the two can overtake the other: the answer to a save, and the notice of a change.
    if (snapshot.serial <= this.#serial) {
      // What was written is not pending any more, so the later one counts for it too.
      const late = Object.keys(written).filter((key) => this.#values[key] !== (this.#pending[key] ?? this.#saved[key]));
      this.#publish(late, late.length ? "outside" : "status");
      return;
    }
    this.#serial = snapshot.serial;
    this.state = snapshot.state;
    if (snapshot.state === "missing") this.#pending = {};
    const next = snapshot.values;
    const outside = Object.keys(next).filter((key) => next[key] !== this.#saved[key] && !(key in written) && !(key in this.#pending));
    this.#saved = { ...next };
    this.#publish(outside, !outside.length ? "status" : snapshot.own || this.#unread ? "launcher" : "outside");
    this.#unread &&= snapshot.state === "unreadable";
    // The file can be written again: save what did not get into it.
    if (this.error && this.state === "ready") void this.flush();
  }

  #publish(keys: string[], from: Update["from"]): void {
    this.#values = { ...this.#saved, ...this.#pending };
    const update = { keys: new Set(keys), from };
    for (const listener of [...this.#listeners]) listener(update);
  }
}
