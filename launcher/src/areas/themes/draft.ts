// The theme in the editor: what the file has, what it is now, and the way back. Without the window, so it can be tested.
import type { CustomTheme } from "../../theme/theme.ts";
import { groups } from "../../theme/tokens.ts";

export type Value = string | number;
/** What is changed as one: "name", "css", or a token with its group, "colors.bg". */
export type Part = string;

export const parts: readonly Part[] = ["name", "author", "base", "css", ...groups.flatMap(({ id, tokens }) => tokens.map((token) => `${id}.${token.id}`))];

const split = (part: Part) => part.split(".") as [string, string | undefined];

export function valueOf(theme: CustomTheme, part: Part): Value | undefined {
  const [group, token] = split(part);
  const own = theme[group];
  return (token ? (own as Record<string, unknown> | undefined)?.[token] : own) as Value | undefined;
}

/** The theme with another value. Undefined takes it out, so that it is the base theme's again. */
export function withValue(theme: CustomTheme, part: Part, value: Value | undefined): CustomTheme {
  const [group, token] = split(part);
  const without = (from: object, key: string) => Object.fromEntries(Object.entries(from).filter(([name]) => name !== key));
  const rest = without(theme, group);
  if (!token) return { ...(value === undefined ? rest : { ...theme, [group]: value }) } as CustomTheme;
  const old = (theme[group] ?? {}) as object;
  const values = value === undefined ? without(old, token) : { ...old, [token]: value };
  return { ...(Object.keys(values).length ? { ...theme, [group]: values } : rest) } as CustomTheme;
}

export const isSame = (one: CustomTheme, other: CustomTheme): boolean => parts.every((part) => valueOf(one, part) === valueOf(other, part));

const MOST = 100;
/** Moving a slider or typing a word is one step back, not one for each value on the way. */
const ONE_STEP = 800;

export class Draft {
  #saved: CustomTheme;
  #now: CustomTheme;
  #past: CustomTheme[] = [];
  #future: CustomTheme[] = [];
  #last: { part: Part; at: number } | undefined;

  constructor(theme: CustomTheme) {
    this.#saved = theme;
    this.#now = theme;
  }

  /** What was saved last, or what the editor began with. */
  get saved(): CustomTheme {
    return this.#saved;
  }

  get now(): CustomTheme {
    return this.#now;
  }

  get isChanged(): boolean {
    return !isSame(this.#saved, this.#now);
  }

  get canUndo(): boolean {
    return this.#past.length > 0;
  }

  get canRedo(): boolean {
    return this.#future.length > 0;
  }

  set(part: Part, value: Value | undefined, at = Date.now()): void {
    if (valueOf(this.#now, part) === value) return;
    const goesOn = this.#last?.part === part && at - this.#last.at < ONE_STEP;
    if (!goesOn) this.#remember();
    this.#last = { part, at };
    this.#now = withValue(this.#now, part, value);
  }

  undo(): void {
    this.#step(this.#past, this.#future);
  }

  redo(): void {
    this.#step(this.#future, this.#past);
  }

  /** Back to what was saved. That can be undone too. */
  discard(): void {
    if (!this.isChanged) return;
    this.#remember();
    this.#last = undefined;
    this.#now = this.#saved;
  }

  /** What is in the file now. The player may have gone on while it was being saved. */
  keep(saved: CustomTheme): void {
    this.#saved = saved;
    this.#last = undefined;
  }

  #remember(): void {
    this.#past.push(this.#now);
    if (this.#past.length > MOST) this.#past.shift();
    this.#future = [];
  }

  #step(from: CustomTheme[], to: CustomTheme[]): void {
    const next = from.pop();
    if (!next) return;
    to.push(this.#now);
    this.#now = next;
    this.#last = undefined;
  }
}
