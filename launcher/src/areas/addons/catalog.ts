// The community mods of release/launcher/mod-catalog.ps1, and fetching one that is turned on.
import catalog from "../../../schema/addons.json" with { type: "json" };
import type { App } from "../../app.ts";
import { say, t } from "../../state/i18n.ts";
import { isOn } from "../../state/values.ts";
import type { KnownMod } from "./facts.ts";

export interface Mod {
  key: string;
  name: string;
  /** On GitHub. */
  repo: string;
  /** The release Jaxe comes with. */
  pin?: unknown;
}

export const mods: readonly Mod[] = catalog.mods;

/** A mod turned on for the first time is fetched now. One that is there and stays out of the game says so. */
export function followSwitches(app: Pick<App, "settings" | "run" | "job" | "toast">, signal: AbortSignal): void {
  let last = Promise.resolve();
  const turnedOn = async ({ key, name }: Mod) => {
    // Turned off again while another one was fetched.
    if (signal.aborted || !isOn(app.settings.values, key)) return;
    // The fact may still be the one from before the click.
    const mod = await app.run<KnownMod>("addons.mod", { key });
    if (mod && !mod.version) await app.job("addons.update", { key });
    else if (mod?.out) app.toast(t("addons.staysOut", name, say(mod.out)), "E946");
  };
  const stop = app.settings.subscribe(({ keys, from }) => {
    if (from !== "user") return;
    // One after the other: the launcher works on one thing at a time.
    for (const mod of mods) if (keys.has(mod.key) && isOn(app.settings.values, mod.key)) last = last.then(() => turnedOn(mod));
  });
  signal.addEventListener("abort", stop);
}
