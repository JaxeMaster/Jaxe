import type { PreviewArea, World } from "../preview.ts";
import type { Launch } from "./facts.ts";

// The real plan of an RX 9070 XT, first with the defaults and then with the sample settings.
const stock = {
  JAXE_UPSCALER: "fsr",
  JAXE_ANTILAG2: "1",
  JAXE_DISPLAY_MODE: "borderless",
  JAXE_PRESENT_CAP: "1",
  JAXE_RT_FAST_TRACE: "1",
  JAXE_SHADER_OPT: "16716287",
  JAXE_CONTROLS: "auto",
  JAXE_OBJECT_DIRECT: "1",
  JAXE_FEED_DIRECT: "1",
  JAXE_PIPELINE_SMOOTH: "1",
  JAXE_TITLE_PRIO_CLAMP: "1",
  JAXE_GUARD_MESH_INDIRECT: "0",
  JAXE_DOF: "off",
  JAXE_WEATHER_FIX: "1",
  JAXE_RAIN_FIX: "1",
  JAXE_THEME: "red",
};
const sample = { JAXE_FRAME_GENERATION: "2x", JAXE_FRAME_GENERATOR: "fsr", JAXE_EVEN_PACING: "1", JAXE_PERF_OVERLAY: "1" };

/** What "Profile" stands for on that PC. */
const profile = {
  Console: "Series X",
  Resolution: "1440p",
  Upscaler: "FSR",
  UpscaleQuality: "monitor",
  FrameRate: "60",
  D_directional_shadow_quality: "medium",
  D_reflection_quality: "medium",
  D_full_size_glass: "off",
  D_full_size_water: "off",
  D_motion_blur: "off",
  D_upscaler_sharpening: "1.0",
  D_exposure: "0.0",
  D_lens_flare_intensity: "1.0",
  ...Object.fromEntries(
    ["texture_detail", "texture_streaming_quality", "lod_scale", "grass_lod", "small_cull_threshold", "global_illumination_quality", "rt_directional_shadows", "rt_dynamic_shadows", "volumetrics_quality", "particle_quality", "hair_gpu_memory_budget"].map((name) => [`D_${name}`, "console"]),
  ),
};

/** The sample plan with the Advanced switches on top, so that one inserted in the guide shows there. */
function launch(extra = "", console = "Profile"): Launch {
  const own = extra
    .split(";")
    .map((entry) => entry.trim().split(/=(.*)/s))
    .filter(([name, value]) => name && value);
  return {
    summary: "RX 9000  |  Series X, 1440p, FSR Quality, 60 fps + FSR 2x frame gen, smooth compiles, Anti-Lag 2",
    stock,
    active: { ...stock, ...sample, ...Object.fromEntries(own) },
    hardware: ["JAXE_HEAP_FIRST_LANE", "JAXE_MESH_COUNTS"],
    profile: { console: console === "Profile" ? "Series X" : console, values: profile },
  };
}

export const preview: PreviewArea = {
  facts: { launch: launch() },
  actions: {
    info: (_: null, { values }: World) => `jaxe launch info (sample)\r\nLaunch summary: ${launch(values.Extra).summary}`,
  },
  refresh: ({ values, fact }) => fact("launch", launch(values.Extra, values.Console)),
};
