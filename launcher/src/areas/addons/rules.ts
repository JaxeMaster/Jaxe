import type { Rules } from "../../state/rules.ts";

/** Every setting of the Mods page can always be changed. What keeps a mod out of the game is said beside it. */
export const rules: Rules = {};

/** Update-ViseMenuLabel: the texts name the key the menu opens with, whatever the player picked inside VISE. */
export function withMenuKey(key: string, text: string, menuKey = "Insert"): string {
  // The translations still name an older key.
  return key.startsWith("lbl.") ? text.replace(/\(VISE, [^)]+\)/, () => `(VISE, ${menuKey})`) : text.replaceAll("Insert", () => menuKey);
}
