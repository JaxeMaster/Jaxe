// What the reference of the switches shows of the next launch: Update-SwitchActive in release/jaxe.ps1.
import type { Launch } from "./facts.ts";

export interface SwitchValues {
  /** What the launcher sets with every choice at its default, or what the engine does without the switch. */
  stock: string | undefined;
  /** The same with the choices as they are. */
  active: string | undefined;
  changed: boolean;
}

export function switchValues({ name, unset }: { name: string; unset: string }, { stock, active }: Launch): SwitchValues {
  const [before, now] = [stock[name] ?? (unset || undefined), active[name] ?? (unset || undefined)];
  // As PowerShell compares: "Off" is "off".
  return { stock: before, active: now, changed: before?.toLowerCase() !== now?.toLowerCase() };
}
