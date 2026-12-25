// What the reference of the switches shows of the next launch: Update-SwitchActive in release/jaxe.ps1.
import { schema } from "../../state/schema.ts";
import type { Launch } from "./facts.ts";

export interface SwitchValues {
  /** What the launcher sets with every choice at its default, or what the engine does without the switch. */
  stock: string | undefined;
  /** The same with the choices as they are. */
  active: string | undefined;
  changed: boolean;
}

/** The switches the guide lists on a PC with such a graphics card. */
export function switchesFor(generation: string | undefined): typeof schema.switches {
  return schema.switches.filter(({ generations }) => !generations || (generation !== undefined && generations.includes(generation)));
}

export function switchValues({ name, unset }: { name: string; unset: string }, { stock, active }: Launch): SwitchValues {
  const [before, now] = [stock[name] ?? (unset || undefined), active[name] ?? (unset || undefined)];
  // As PowerShell compares: "Off" is "off".
  return { stock: before, active: now, changed: before?.toLowerCase() !== now?.toLowerCase() };
}
