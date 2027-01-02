// What the search looks through: every setting, tool, fix, switch of the guide and card of Play and System with its
// texts, in the language of now.
import raw from "../../schema/controls.json" with { type: "json" };
import { choiceText, has, helpParagraphs, t } from "./i18n.ts";
import { rows, schema, type Page, type Row } from "./schema.ts";
import type { Entry } from "./search.ts";
import { withoutStar } from "./values.ts";

const controls = raw.controls as [string, string[]][];

export interface Card {
  /** The page it belongs to. A switch of the guide belongs to System, where the guide opens. */
  page: "Tools" | "Fixes" | "Controls" | "Play" | "System";
  id: string;
  group: string;
  glyph: string;
  name: string;
  text: string;
}

/** Tools that became something else than in the PowerShell launcher: the keys of their name and text. */
const renamed: Record<string, readonly [name: string, text: string]> = {
  "Tester Key": ["reports.testerLogin", "reports.testerAbout"],
};

/** The cards of the Play page: their headings, and what they say at one time or another, whatever the PC is. */
const play: readonly { id: string; name: string; texts: readonly string[] }[] = [
  { id: "folder", name: "play.gameFolder", texts: ["ui.setup", "ui.setupSub", "play.openGame", "play.openSaves"] },
  { id: "hardware", name: "hardware.thisPc", texts: ["ui.pageTitle", "ui.pageDesc"] },
  { id: "profiles", name: "play.profile", texts: ["ui.profileReset", "play.prof.RX 9000", "play.prof.RX 7000", "play.prof.RX 6000", "play.prof.Other"] },
  { id: "quick", name: "sec.Quick setup", texts: ["play.detect", "ui.detectDesc", "play.tune", "play.tuneNote"] },
  { id: "session", name: "sec.Last session", texts: ["ui.lsNone"] },
  { id: "setups", name: "sec.Saved setups", texts: ["slot.Load", "slot.Save", "slot.rename"] },
];

/** The cards between the settings of System, in the same way. */
const system: typeof play = [{ id: "assistants", name: "mcp.title", texts: ["mcp.about", "mcp.level", "mcp.manual", "mcp.manual.entry"] }];

/** The cards beside the fixes, in the same way. */
const fixes: typeof play = [{ id: "shaderHeap", name: "fixes.heapTitle", texts: ["fixes.heapSetWhat", "fixes.heapEffect"] }];

/** The switches of the guide by name: two of them are there twice, for different graphics cards. */
export const switchNames: readonly string[] = [...new Set(schema.switches.map(({ name }) => name))];

/** The tools, the fixes, the actions of the game that have keys, the cards of Play and System and the switches. */
export function allCards(): Card[] {
  return [
    ...schema.tools.map(({ group, icon: glyph, name }): Card => ({
      page: "Tools",
      id: `Tools/${name}`,
      group: has(`sec.${group}`) ? t(`sec.${group}`) : group,
      glyph,
      name: t(renamed[name]?.[0] ?? `tool.${name}`),
      text: t(renamed[name]?.[1] ?? `tooldesc.${name}`),
    })),
    ...schema.fixes.map(({ key, icon: glyph }): Card => ({ page: "Fixes", id: `Fixes/${key}`, group: "", glyph, name: t(`fix.${key}.title`), text: t(`fix.${key}.desc`) })),
    ...fixes.map(({ id, name, texts }): Card => ({ page: "Fixes", id: `Fixes/${id}`, group: "", glyph: "", name: t(name), text: texts.map((key) => t(key)).join(" ") })),
    ...controls.map(([key]): Card => ({ page: "Controls", id: `Controls/${key}`, group: t("controls.title"), glyph: "", name: t(`controls.act.${key}`), text: has(`controls.act.${key}.about`) ? t(`controls.act.${key}.about`) : "" })),
    ...play.map(({ id, name, texts }): Card => ({ page: "Play", id: `Play/${id}`, group: "", glyph: "", name: t(name), text: texts.map((key) => t(key)).join(" ") })),
    ...system.map(({ id, name, texts }): Card => ({ page: "System", id: `System/${id}`, group: "", glyph: "", name: t(name), text: texts.map((key) => t(key)).join(" ") })),
    ...switchNames.map((name): Card => ({ page: "System", id: `Switches/${name}`, group: t("lbl.Extra"), glyph: "E8FD", name, text: t(`sw.${name}`) })),
  ];
}

/** Words a player may type that are in no name or help text, from the PowerShell launcher's search. */
const extra: Record<string, string> = {
  Controls: "keybinds bindings rebind remap keys buttons",
  Theme: "look redline legacy",
  LensEffects: "starburst streaks ghosts bloom flare glare precision exposure",
  AmdNrQuickNr: "dlss 5 dlss5 mochi amd-nr",
};

/**
 * Other names for a thing, separated by commas, in any language: abbreviations, and what players call it elsewhere.
 * Typed as a whole, one of them finds its setting or card before everything that only mentions the word.
 */
export const otherNames: Record<string, string> = {
  Resolution: "res, screen resolution, display resolution",
  CameraFov: "fov, field of view",
  Hdr: "hdr10, high dynamic range",
  Anisotropy: "af, anisotropic, anisotropic filtering, anisotropy",
  VSync: "vertical sync, tearing",
  Upscaler: "upscaling, super resolution, fsr, xess",
  UpscaleQuality: "render scale, resolution scale, render resolution",
  Taa: "aa, anti aliasing, antialiasing",
  FrameRate: "fps, fps cap, fps limit, fps limiter, frame limit, frame limiter, frame rate limit, framerate, max fps, bildrate",
  StreamBudget: "vram, video memory",
  D_texture_detail: "texture quality, texture detail",
  D_lod_scale: "lod, level of detail",
  DrawDistance: "view distance, render distance, sichtweite",
  D_directional_shadow_quality: "shadow quality",
  D_screen_lighting: "experimental lighting, screen lighting",
  D_global_illumination_quality: "gi",
  D_rt_directional_shadows: "rt, ray tracing, raytracing, ray traced, dxr",
  D_rt_dynamic_shadows: "rt, ray tracing, raytracing, ray traced, dxr",
  D_volumetrics_quality: "volumetric fog, volumetric clouds",
  DepthOfField: "dof, bokeh",
  D_upscaler_sharpening: "sharpness, sharpen",
  D_exposure: "brightness, gamma",
  FrameGen: "fg, framegen, frame gen, frame interpolation",
  AmdNrFgMode: "mfg, multi frame generation",
  AntiLag: "antilag, latency, input lag",
  AmdNrQuickNr: "nr",
  AmdNrRtgi: "ray tracing, raytracing, ray traced global illumination",
  FwOn: "reprojection, timewarp",
  FirstPerson: "fpp, first person",
  Multiplayer: "mp, online, coop",
  UiScale: "dpi, zoom",
  DiscordPresence: "rpc",
  Window: "display mode, window mode",
  Overlay: "fps counter, performance overlay",
  Intro: "intro, skip intro, logos",
  Extra: "switches, environment variables, env, launch options, arguments, overrides, flags",
  "Play/hardware": "hardware, specs, pc, gpu, graphics card, vram, ram, cpu, processor, rebar, resizable bar, page file, pagefile",
  "Play/quick": "auto tune, autotune, detect",
  "Play/setups": "slots, presets",
  "System/assistants": "mcp, claude, claude code, codex, chatgpt, ai, ki",
};

/**
 * The switches of the engine that a setting decides, from src-tauri/src/launch: what the player reads in the guide, in
 * a log or in a report, and types to find the setting behind it.
 */
export const switchesOf: Record<string, string> = {
  Resolution: "JAXE_ULTRAWIDE JAXE_ULTRAWIDE_OPTIONS",
  Hdr: "JAXE_HDR JAXE_HDR_PAPER_WHITE",
  HdrPaperWhite: "JAXE_HDR_PAPER_WHITE",
  Anisotropy: "JAXE_ANISOTROPY JAXE_ANISOTROPY_ALL",
  VSync: "JAXE_VSYNC",
  Upscaler: "JAXE_UPSCALER",
  FsrVersion: "JAXE_FSR_FG_VERSION",
  Taa: "JAXE_UPSCALER",
  PauseFps: "JAXE_PAUSE_FPS",
  LoadingFps: "JAXE_LOADING_FPS",
  BackgroundFps: "JAXE_BACKGROUND_FPS",
  UploadMode: "JAXE_FEED_DIRECT JAXE_GPU_UPLOAD JAXE_STAGED_UPLOAD_BATCH",
  DirectObjects: "JAXE_OBJECT_DIRECT",
  DirectPieces: "JAXE_PIECES_DIRECT",
  UploadReserve: "JAXE_UPLOAD_RESERVE_MB",
  MemoryManagement: "JAXE_MEMORY_AUTO",
  StreamBudget: "JAXE_STREAM_AUTO",
  CrashFix: "JAXE_HEAP_FIRST_LANE JAXE_MESH_COUNTS JAXE_RX6000_LIVE_LANES JAXE_RX6000_QUAD_EDGES JAXE_RX6000_GLASS_OPT",
  MeshGuard: "JAXE_GUARD_MESH_INDIRECT",
  Engine: "JAXE_SHADER_REPLACE",
  CrowdDensity: "JAXE_CROWD_DENSITY",
  TrafficDensity: "JAXE_TRAFFIC_DENSITY",
  ShadowDistance: "JAXE_SHADOW_DISTANCE",
  ShadowCascades: "JAXE_SHADOW_CASCADES",
  D_reflection_quality: "JAXE_FULL_SIZE_REFLECTIONS",
  WeatherFix: "JAXE_WEATHER_FIX",
  RainFix: "JAXE_RAIN_FIX",
  Vignette: "JAXE_VIGNETTE",
  DepthOfField: "JAXE_DOF",
  SpeckleFilter: "JAXE_MOTION_DENOISE",
  HeatHaze: "JAXE_HEAT_HAZE",
  LensEffects: "JAXE_FOCUSED_FLARES JAXE_STARBURST JAXE_LENS_GHOSTS JAXE_SOFT_BLOOM",
  StarburstStrength: "JAXE_STARBURST",
  GhostStrength: "JAXE_LENS_GHOSTS",
  LensBloom: "JAXE_SOFT_BLOOM",
  LensPrecision: "JAXE_GLARE_PRECISION JAXE_BLOOM_PRECISION",
  LensExposure: "JAXE_EXPOSURE_WAIT JAXE_UPSCALER_AUTO_EXPOSURE",
  FrameGen: "JAXE_XESS_FG JAXE_XESS_FG_UNCAPPED JAXE_FRAME_GENERATION JAXE_FRAME_GENERATOR JAXE_REFLEX JAXE_FG_LABEL JAXE_EVEN_PACING",
  FsrFgPacing: "JAXE_FSR_FG_SWAPCHAIN",
  AntiLag: "JAXE_ANTILAG2",
  AmdNrFgMode: "JAXE_XESS_FG JAXE_XESS_FG_UNCAPPED JAXE_FRAME_GENERATION JAXE_FRAME_GENERATOR",
  AmdNrRuntime: "JAXE_NR_SHOWN",
  AmdNrRtgi: "JAXE_NR_SHOWN",
  AmdNrGi: "JAXE_NR_SHOWN",
  AmdNrLook: "JAXE_NR_SHOWN",
  AmdNrEnabled: "JAXE_NR_SHOWN JAXE_NR_PROXY",
  AmdNrProxy: "JAXE_NR_PROXY",
  FwOn: "JAXE_FRAME_WARP",
  FwWithFg: "JAXE_FRAME_WARP_WITH_FG",
  FwEdge: "JAXE_FRAME_WARP_EDGE",
  FwSmooth: "JAXE_FRAME_WARP_SMOOTH",
  FwPad: "JAXE_FRAME_WARP_PAD_DPS",
  FwOverscan: "JAXE_FRAME_WARP_OVERSCAN",
  FwStrength: "JAXE_FRAME_WARP_STRENGTH",
  FwMaxDeg: "JAXE_FRAME_WARP_MAX_DEG",
  FwFov: "JAXE_FRAME_WARP_FOV",
  Controls: "JAXE_CONTROLS JAXE_MNK JAXE_INPUT_BACKEND",
  Prompts: "JAXE_PROMPTS",
  FirstPerson: "JAXE_FIRST_PERSON",
  Mods: "JAXE_NO_MODS",
  Ultimate: "JAXE_OWNED_ADDONS",
  Theme: "JAXE_THEME JAXE_THEME_ACCENT JAXE_THEME_BG",
  Window: "JAXE_DISPLAY_MODE JAXE_BORDERLESS_SHORT JAXE_NO_TEARING",
  Overlay: "JAXE_PERF_OVERLAY",
  OverlayCorner: "JAXE_PERF_CORNER",
  Intro: "JAXE_STARTUP_PROFILE",
  Compile: "JAXE_PIPELINE_SMOOTH",
  CompileThreads: "JAXE_PRELOAD_THREADS",
  ShaderOptimizer: "JAXE_PROBE_OPT",
  WaveWidth: "JAXE_HOST_MAX_WAVE",
  CrashData: "JAXE_D3D12_DRED",
  DebugMode: "JAXE_LOG JAXE_CARD_TIMES JAXE_PERF_LOG JAXE_STACKS JAXE_D3D12_DRED",
};

const list = (text: string | undefined, by: string | RegExp): string[] => (text ?? "").split(by).map((part) => part.trim()).filter(Boolean);

/** Choices that many settings have (Off, On, Auto, Profile, the levels) tell nothing about one of them. */
const MANY = 6;

function choicesOf(shared: ReadonlyMap<string, number>, { key, kind, choices }: Row): string[] {
  if (kind === "slider" || kind === "text") return [];
  const own = choices.filter((value) => (shared.get(withoutStar(value)) ?? 0) <= MANY);
  return [...new Set(own.flatMap((value) => [withoutStar(value), withoutStar(choiceText(key, value))]))];
}

/** One entry per setting, by its key, then one per card, by its id. */
export function searchEntries(cards: readonly Card[]): Entry[] {
  const shared = new Map<string, number>();
  for (const { row } of rows.values()) for (const value of new Set(row.choices.map(withoutStar))) shared.set(value, (shared.get(value) ?? 0) + 1);
  return [
    ...[...rows].map(([key, { row, section }]) => ({
      id: key,
      name: t(`lbl.${key}`),
      text: [...helpParagraphs(key), t(`sec.${section.title}`), extra[key] ?? ""].join(" "),
      keys: [key, ...list(switchesOf[key], " ")],
      alias: list(otherNames[key], ","),
      choices: choicesOf(shared, row),
    })),
    // A switch of the guide is looked up; a setting or a tool with the word in its name is what was meant.
    ...cards.map(({ id, name, text, group }) => ({ id, name, text: `${text} ${group}`, alias: list(otherNames[id], ","), minor: id.startsWith("Switches/") })),
  ];
}

export interface Found {
  page: Page;
  rows: Row[];
  cards: Card[];
  /** Its cards stand above its rows: the best of them is a better hit than every row. */
  cardsFirst: boolean;
}

/**
 * What a search found, for showing it: the pages in the order of their best hit, and the rows and the cards of each in
 * the order of the hits. `ids` are the hits, the best first; `shown` leaves cards out that are not there now.
 */
export function foundByPage(ids: readonly string[], cards: readonly Card[], shown: (card: Card) => boolean = () => true): Found[] {
  const place = new Map(ids.map((id, at) => [id, at]));
  const at = (id: string) => place.get(id) ?? Infinity;
  return schema.pages
    .map((page) => {
      const own = page.sections
        .flatMap((section) => section.rows)
        .filter((row) => place.has(row.key))
        .sort((a, b) => at(a.key) - at(b.key));
      const found = cards.filter((card) => card.page === page.key && place.has(card.id) && shown(card)).sort((a, b) => at(a.id) - at(b.id));
      const [row, card] = [own[0] ? at(own[0].key) : Infinity, found[0] ? at(found[0].id) : Infinity];
      return { best: Math.min(row, card), found: { page, rows: own, cards: found, cardsFirst: card < row } };
    })
    .filter(({ best }) => best !== Infinity)
    .sort((a, b) => a.best - b.best)
    .map(({ found }) => found);
}
