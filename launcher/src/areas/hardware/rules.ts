// Rows that depend on the graphics card and on the engine that runs for it: Update-ShaderOptimizerView,
// Update-LensEffectsView and the lock of Global illumination in Set-Val of release/jaxe.ps1.
import type { Rules, World } from "../../state/rules.ts";

const is = (value: string | undefined, other: string) => (value ?? "").toLowerCase() === other.toLowerCase();

const pack = new Set(["PackStorage", "PackTextures", "PackRam", "PackApu", "PackDsp"]);
const packLocked = (key: string, world: World) => pack.has(key) && !is(world.values.SupportPack, "Custom");
const custom = new Set(["StarburstStrength", "GhostStrength", "LensBloom", "LensPrecision", "LensExposure"]);
const overrides = /(^|;)\s*JAXE_(FOCUSED_FLARES|STARBURST|LENS_GHOSTS|SOFT_BLOOM|MASKED_GLARE|UNMASKED_GLARE|GLARE_PRECISION|BLOOM_PRECISION|EXPOSURE_WAIT|UPSCALER_AUTO_EXPOSURE)=/i;

/** Ultra reflections go with High global illumination, except in the older engine. The saved pick stays for later. */
const isLocked = ({ values, facts }: World) => is(values.D_reflection_quality, "ultra") && facts.engine?.old === false;

/** Get-LensEffectsIssue: why the engine cannot do the lens effects. */
function lensIssue({ values, facts: { engine } }: World): string | undefined {
  if (is(values.Engine, "RX 6000 build")) return "hardware.lensNewest";
  if (!engine || engine.lens) return;
  return engine.old ? "hardware.lensNewest" : "hardware.lensUpdate";
}

function lensHint(world: World): string | undefined {
  if (overrides.test(world.values.Extra ?? "")) return "lens.override";
  if (is(world.values.LensEffects, "Focused")) return "lens.focused";
  if (is(world.values.LensEffects, "Soft")) return "lens.soft";
  if (is(world.values.LensEffects, "Custom")) return "lens.custom";
  return;
}

export const rules: Rules = {
  availability({ key }, world) {
    if (packLocked(key, world)) return { enabled: false };
    if (key === "ShaderOptimizer" && world.facts.engine?.old) return { enabled: false, why: "probe.newest", resets: true };
    // No way back to the default here: it would replace the saved pick, which the row does not show.
    if (key === "D_global_illumination_quality" && isLocked(world)) return { enabled: false };
    if (key === "LensEffects") {
      const issue = lensIssue(world);
      return issue ? { enabled: false, why: issue, resets: true } : { enabled: true, why: lensHint(world) };
    }
    return;
  },
  visible({ key }, world) {
    if (custom.has(key)) return !lensIssue(world) && is(world.values.LensEffects, "Custom");
    if (key === "D_lens_flare_intensity") return !is(world.values.Engine, "RX 6000 build") && world.facts.engine?.flare !== false;
    return;
  },
  shown({ key }, world) {
    if (packLocked(key, world)) {
      return is(world.values.SupportPack, "Auto") && world.facts.launch?.support?.includes(key.slice(4).toLowerCase()) ? "On" : "Off";
    }
    return key === "D_global_illumination_quality" && isLocked(world) ? "high" : undefined;
  },
  counts: ({ key }, world) => !packLocked(key, world) && (key !== "LensEffects" || !lensIssue(world)),
};
