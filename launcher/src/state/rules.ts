// When a row can be used, and when it is there at all. The areas have the rules of their own pages; none of this
// touches the document, so tests run it directly.
import { rules as addons } from "../areas/addons/rules.ts";
import { rules as fixes } from "../areas/fixes/rules.ts";
import { rules as hardware } from "../areas/hardware/rules.ts";
import { rules as neural } from "../areas/neural/rules.ts";
import { rules as play } from "../areas/play/rules.ts";
import type { Known } from "./facts.ts";
import type { Row } from "./schema.ts";
import { availability as basic, isChanged as differs, type Availability, type Values } from "./values.ts";

export interface World {
  values: Values;
  facts: Known;
  /** The older engine for RX 6000 cards is installed. */
  rx6000: boolean;
}

/** An area's rules. Undefined: this area has nothing to say about the row. */
export interface Rules {
  availability?(row: Row, world: World): Availability | undefined;
  visible?(row: Row, world: World): boolean | undefined;
  /** What the row's default is on this PC, when that is not `row.base`. */
  base?(row: Row, world: World): string | undefined;
}

const all: readonly Rules[] = [hardware, play, fixes, addons, neural];

export function availability(row: Row, world: World): Availability {
  for (const rules of all) {
    const own = rules.availability?.(row, world);
    if (own) return own;
  }
  return basic(row, world.values, world.rx6000);
}

export const visible = (row: Row, world: World): boolean => all.every((rules) => rules.visible?.(row, world) !== false);

export function baseOf(row: Row, world: World): string {
  for (const rules of all) {
    const own = rules.base?.(row, world);
    if (own !== undefined) return own;
  }
  return row.base;
}

/** Whether the row counts as changed. One that is not there does not. */
export const isChanged = (row: Row, world: World): boolean => visible(row, world) && differs({ ...row, base: baseOf(row, world) }, world.values);
