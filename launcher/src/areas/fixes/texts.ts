// What the Fixes page says, without anything of the document, so that tests can read it.
import type { Known } from "../../state/facts.ts";
import { t } from "../../state/i18n.ts";
import type { Fixes, FixRow, Flicker, ShaderHeap } from "./facts.ts";

export function flickerTitle({ generation, console }: Flicker): string {
  return [t("shadow.title"), generation, console].filter(Boolean).join("  ·  ");
}

export function flickerText({ state, action }: Flicker): string {
  return [t(`shadow.${state}`), action && t(`shadow.${action}`)].filter(Boolean).join("  ");
}

/** What the last game's card on the Play page says instead of its own text when that game had flicker in it. */
export function flickerTip({ flicker }: Known): string | undefined {
  if (!flicker?.news) return;
  return `${t(`shadow.${flicker.state}`)}  ${t("nav.Fixes")} → ${t("shadow.title")}`;
}

const states = { unavailable: "ui.fixUnavailable", auto: "ui.fixAuto", on: "ui.fixOn", off: "ui.fixOff" };

export const fixState = ({ state }: FixRow): string => t(states[state]);

/** The help of a fix, and which switches of the player's own it overrides. */
export function fixAbout(key: string, row: FixRow | undefined): string {
  const about = t(`fix.${key}.desc`);
  return row?.ignored.length ? `${about} ${t("ui.fixIgnored", row.ignored.join(", "))}` : about;
}

/** The number at the page's name, with its words. */
export function fixCount(fixes: Fixes | undefined): { count: number; text: string } {
  const count = fixes?.applied ?? 0;
  return { count, text: `${count} ${t(count === 1 ? "ui.fixCountOne" : "ui.fixCountMany")}` };
}

/** The state of NVIDIA's shader heap in a few words, for its chip. */
export function heapState({ state, mb }: ShaderHeap): string {
  if (state === "set") return t("fixes.heapSet", mb ?? 0);
  return t(state === "notSet" ? "fixes.heapNotSet" : "fixes.heapUnknown");
}

/** What its card says: what the heap is, and why nothing is offered when nothing is. */
export function heapAbout({ state, foreign, wantMb }: ShaderHeap): string {
  const why = state === "unknown" ? t("fixes.heapUnknownAbout") : foreign ? t("fixes.heapForeign") : "";
  return [t("fixes.heapAbout", wantMb), why].filter(Boolean).join(" ");
}
