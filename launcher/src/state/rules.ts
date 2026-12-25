// When a row can be used, and when it is there at all. The areas have the rules of their own pages; none of this
// touches the document, so tests run it directly.
import { rules as addons } from "../areas/addons/rules.ts";
import { rules as fixes } from "../areas/fixes/rules.ts";
import { rules as hardware } from "../areas/hardware/rules.ts";
import { rules as neural } from "../areas/neural/rules.ts";
import { rules as play } from "../areas/play/rules.ts";
import { rules as shaders } from "../areas/shaders/rules.ts";
import type { Known } from "./facts.ts";
import type { Row } from "./schema.ts";
import { availability as basic, isChanged as differs, isCounted, same, shown as saved, type Availability, type Values } from "./values.ts";

export interface World {
  values: Values;
  facts: Known;
  /** The older engine for RX 6000 cards is installed. */
  rx6000: boolean;
}

/** An area's rules. Undefined: this area has nothing to say about the row. */
export interface Rules {
  /** What is left of the row's choices now. */
  offers?(row: Row, choices: readonly string[], world: World): readonly string[];
  availability?(row: Row, world: World): Availability | undefined;
  visible?(row: Row, world: World): boolean | undefined;
  /** What the row's default is on this PC, when that is not `row.base`. */
  base?(row: Row, world: World): string | undefined;
  /** What the row shows instead of the saved value, which stays as it is. */
  shown?(row: Row, world: World): string | undefined;
  /** False: what the row is set to does nothing now, so it does not count as changed. */
  counts?(row: Row, world: World): boolean | undefined;
}

const all: readonly Rules[] = [hardware, play, fixes, addons, neural, shaders];

export function availability(row: Row, world: World): Availability {
  for (const rules of all) {
    const own = rules.availability?.(row, world);
    if (own) return own;
  }
  return basic(row, world.values, world.rx6000);
}

/** Those of a row's choices that can be picked now. */
export const offered = (row: Row, choices: readonly string[], world: World): readonly string[] =>
  all.reduce((left, rules) => rules.offers?.(row, left, world) ?? left, choices);

export const visible = (row: Row, world: World): boolean => all.every((rules) => rules.visible?.(row, world) !== false);

export function baseOf(row: Row, world: World): string {
  for (const rules of all) {
    const own = rules.base?.(row, world);
    if (own !== undefined) return own;
  }
  return row.base;
}

/** The choice the row shows. */
export function shown(row: Row, world: World): string {
  for (const rules of all) {
    const own = rules.shown?.(row, world);
    if (own !== undefined) return saved(row, { ...world.values, [row.key]: own });
  }
  return saved(row, world.values);
}

/** What the help panel compares: also a row whose setting does nothing now has another value than its default. */
export const isOther = (row: Row, world: World): boolean => isCounted(row) && !same(shown(row, world), baseOf(row, world));

/** Whether the player can set the row back to its default. */
export function resets(row: Row, world: World): boolean {
  const { enabled, resets: anyway } = availability(row, world);
  return isOther(row, world) && (enabled || anyway === true);
}

/** Whether the row counts as changed. One that is not there does not. */
export const isChanged = (row: Row, world: World): boolean =>
  visible(row, world) && all.every((rules) => rules.counts?.(row, world) !== false) && differs({ ...row, base: baseOf(row, world) }, world.values);
