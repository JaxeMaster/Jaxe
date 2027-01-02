import type { Area } from "./area.ts";
import { area as addons } from "./addons/index.ts";
import { area as controls } from "./controls/index.ts";
import { area as fixes } from "./fixes/index.ts";
import { area as hardware } from "./hardware/index.ts";
import { area as launch } from "./launch/index.ts";
import { area as mcp } from "./mcp/index.ts";
import { area as neural } from "./neural/index.ts";
import { area as play } from "./play/index.ts";
import { area as reports } from "./reports/index.ts";
import { area as saves } from "./saves/index.ts";
import { area as shaders } from "./shaders/index.ts";
import { area as start } from "./start/index.ts";
import { area as themes } from "./themes/index.ts";
import { area as transfer } from "./transfer/index.ts";
import { area as tune } from "./tune/index.ts";
import { area as updates } from "./updates/index.ts";

export const areas: readonly Area[] = [hardware, launch, start, play, fixes, addons, neural, saves, shaders, transfer, controls, updates, tune, reports, themes, mcp];

/** What every area has under a name: `each("above", "Neural")`. */
export function each<K extends "pages" | "cards" | "above" | "actions" | "under" | "tools" | "badges">(part: K, name: string): NonNullable<Area[K]>[string][] {
  return areas.flatMap((area) => {
    const own = area[part]?.[name];
    return own === undefined ? [] : [own as NonNullable<Area[K]>[string]];
  });
}
