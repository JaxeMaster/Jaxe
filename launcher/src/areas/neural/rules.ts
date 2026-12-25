// The rows of Neural rendering: which are there, and what the quick setup makes of them. Test-NeuralRow,
// Resolve-AmdNrQuick, Get-NeuralChoices and Update-NeuralView in release/jaxe.ps1.
import type { Rules, World } from "../../state/rules.ts";
import { rows } from "../../state/schema.ts";
import { isOn, type Values } from "../../state/values.ts";
import type { PackageId, Packages } from "./facts.ts";

const NATIVE = "Native Mochi";
const same = (a: string | undefined, b: string) => (a ?? "").toLowerCase() === b.toLowerCase();

export const isNative = (values: Values) => same(values.AmdNrQuickNr, NATIVE);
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
  // The runtime inside the engine needs no AMD-NR, but its frame generation can still be on.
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
export const hasAmdNr = (values: Values) => !isNative(values) && (isQuick(values) || isOn(values, "AmdNrEnabled"));

const isOffered = ({ values, facts: { hardware } }: World) => isNative(values) || (hardware?.isAmd === true && /^RDNA[34]$/.test(hardware.generation));

export const rules: Rules = {
  visible({ key }, { values }) {
    if (key === "AmdNrQuickNr" || rows.get(key)?.page.key !== "Neural") return;
    if (key === "AmdNrQuickPreset") return isQuick(values) || isNative(values);
    if (isNative(values)) return same(values.AmdNrQuickPreset, "Custom") && ["AmdNrPlacement", "AmdNrWorkingScale", "AmdNrInterleave"].includes(key);
    return hasAmdNr(values);
  },
  availability({ key }, { values }) {
    if (key !== "AmdNrRuntime" && key in overrides(values)) return { enabled: false };
    return;
  },
  shown({ key }, { values }) {
    // Adaptive belongs to AMD-NR. It stays saved, and does what Off does.
    if (key === "AmdNrInterleave" && isNative(values) && same(values[key], "Adaptive")) return "Off";
    return overrides(values)[key];
  },
  counts: ({ key }, { values }) => (key in overrides(values) ? false : undefined),
  offers({ key }, choices, world) {
    if (key === "AmdNrQuickNr" && !isOffered(world)) return choices.filter((choice) => choice !== NATIVE);
    if (key === "AmdNrRuntime" && isQuick(world.values)) return choices.filter((choice) => choice !== "Off");
    if (key === "AmdNrInterleave" && isNative(world.values)) return choices.filter((choice) => choice !== "Adaptive");
    return choices;
  },
};
