// What the Play page says, put together from the facts.
import { languageTag, t } from "../../state/i18n.ts";
import type { PlayProfile, PlayStatus, Series, Session } from "./facts.ts";

/** Format-CacheSize. */
export function size(bytes: number): string {
  const units: [string, number][] = [["GiB", 2 ** 30], ["MiB", 2 ** 20], ["KiB", 2 ** 10]];
  const [unit, one] = units.find(([, least]) => bytes >= least) ?? ["B", 1];
  return `${(bytes / one).toLocaleString(languageTag(), { maximumFractionDigits: 2, useGrouping: false })} ${unit}`;
}

/** Set-StatusLine: the cache and the mods. `more` is its tooltip. */
export function statusText(status: PlayStatus): { text: string; more?: string } {
  const { cache, dll, luau } = status;
  const off = [status.modsOff && t("ui.statusModsOff"), status.menuOff && t("ui.statusMenuOff")].filter(Boolean);
  const shaders = cache && t("ui.cacheShaders", size(cache.shaders));
  const total = cache ? size(cache.shaders + cache.pipelines + cache.dstorage + cache.other) : t(status.measured ? "ui.unknown" : "ui.cacheMeasuring");
  const summary = [t("ui.cacheTotal", total), shaders].filter(Boolean).join("   ·   ");
  const text = t("ui.statusLine", summary, dll + luau, dll, luau, off.length ? `  (${off.join(", ")})` : "");
  return {
    text: status.saves ? `${text}\n${t("tool.Save Profiles")}  ${status.saves}` : text,
    ...(cache && { more: `${shaders}\n${t("ui.cacheDetails", size(cache.pipelines), size(cache.dstorage), size(cache.other))}` }),
  };
}

/** The advice of Set-LastSessionCard. */
export function sessionTip({ busy, freezes }: Session): string {
  if (busy && busy < 45) return t("ui.lsTipCpu");
  return t(freezes > 2 ? "ui.lsTipFreeze" : "ui.lsTipOk");
}

/** "18:30" */
export const clock = (time: number | string): string => new Date(time).toLocaleTimeString(languageTag(), { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

/** "24 Dec 18:30": the day comes first in English too, as `d MMM` has it. */
export function dayAndClock(time: string): string {
  const tag = languageTag();
  return `${new Date(time).toLocaleDateString(tag === "en" ? "en-GB" : tag, { day: "numeric", month: "short" })}  ${clock(time)}`;
}

/** What a saved setup says about itself. */
export function setupState(full: boolean, saved: string | null): string {
  if (!full) return t("ui.slotEmpty");
  return saved ? t("ui.slotSaved", saved.slice(0, 16).replace("T", "  ")) : t("ui.slotFull");
}

/** Name and description of a card. *Other* stands for this PC's RX 400 or 500, which has no card of its own. */
export function cardText({ series, text }: { series: Series; text: string }, profile: PlayProfile | undefined): [name: string, about: string] {
  if (series === "Other" && profile?.polaris) return ["RX 400/500", t("ui.polarisAuto")];
  const [name = "", about = ""] = t(text).split("\n");
  return [name, about];
}
