// The rows of Neural rendering: which are there, and what the quick setup makes of them. Test-NeuralRow,
// Resolve-AmdNrQuick, Get-NeuralChoices and Update-NeuralView in release/jaxe.ps1.
import type { Rules } from "../../state/rules.ts";
import { rows } from "../../state/schema.ts";
import { GONE, isOn, type Values } from "../../state/values.ts";
import type { PackageId, Packages } from "./facts.ts";

const same = (a: string | undefined, b: string) => (a ?? "").toLowerCase() === b.toLowerCase();

const isNative = (values: Values) => same(values.AmdNrQuickNr, GONE);
export const isQuick = (values: Values) => isOn(values, "AmdNrQuickNr");

/** What the preset of the quick setup puts in place of the player's own picks, which stay saved. */
export function overrides(values: Values): Record<string, string> {
  if (!isQuick(values)) return {};
  const own: Record<string, string> = { AmdNrEnabled: "On" };
  if (same(values.AmdNrRuntime, "Off")) own.AmdNrRuntime = "Auto";
  const preset = values.AmdNrQuickPreset;
  if (same(preset, "Custom")) return own;
  const pick = (quality: string, balanced: string, fast: string) => (same(preset, "Quality") ? quality : same(preset, "Low latency") ? fast : balanced);
  return {
    ...own,
    AmdNrFgPacing: pick("Smooth (Extra pacing)", "Auto", "Low latency"),
    AmdNrPasses: pick("3", "2", "1"),
    AmdNrPlacement: pick("After upscaling (Sharper)", "Before upscaling (Faster)", "Before upscaling (Faster)"),
    AmdNrWorkingScale: pick("100%", "85%", "67%"),
    AmdNrFastMode: pick("Auto", "Auto", "On"),
    AmdNrInterleave: pick("Off", "Off", "On (Faster)"),
  };
}

/** The part of the settings that decides about downloads, with the quick setup filled in. */
function resolved(values: Values): Values {
  // AMD-NR stays off with it, but the frame generation of the suite can still be on.
  return isNative(values) ? { ...values, AmdNrEnabled: "Off", AmdNrRuntime: "Off" } : { ...values, ...overrides(values) };
}

/** Whether a package that these settings need is not installed. */
export function isMissing(values: Values, packages: Packages): boolean {
  const now = resolved(values);
  const suite = isOn(now, "AmdNrEnabled");
  const [frames = "", mode = "", runtime = ""] = [now.FrameGen, now.AmdNrFgMode, now.AmdNrRuntime];
  const needed: Partial<Record<PackageId, boolean>> = {
    suite: suite || /\(AMD-NR\)$/i.test(frames),
    mochi: suite && /^Mochi/i.test(runtime),
    xess: (suite && /^XeFG/i.test(mode)) || /^XeSS [56]x \(AMD-NR\)$/i.test(frames),
  };
  return Object.entries(needed).some(([id, is]) => is && !packages[id as PackageId].installed);
}

/** What "Download All Needed" has to get. */
export const stillNeeded = (packages?: Packages): PackageId[] => (["suite", "mochi", "xess"] as const).filter((id) => !packages?.[id].installed);

/** The packages belong to AMD-NR, so their card goes with its rows. */
export const hasAmdNr = (values: Values) => isQuick(values) || (isOn(values, "AmdNrEnabled") && !isNative(values));

export const rules: Rules = {
  visible({ key }, { values }) {
    if (key === "AmdNrQuickNr" || rows.get(key)?.page.key !== "Neural") return;
    return key === "AmdNrQuickPreset" ? isQuick(values) : hasAmdNr(values);
  },
  availability({ key }, { values }) {
    if (key !== "AmdNrRuntime" && key in overrides(values)) return { enabled: false };
    if (key === "AmdNrQuickNr" && isNative(values)) return { enabled: true, why: "neural.nativeGone" };
    return;
  },
  shown: ({ key }, { values }) => overrides(values)[key],
  counts: ({ key }, { values }) => (key in overrides(values) ? false : undefined),
  offers: ({ key }, choices, { values }) => (key === "AmdNrRuntime" && isQuick(values) ? choices.filter((choice) => choice !== "Off") : choices),
};
