import type { Text } from "../../state/i18n.ts";
import type { PreviewArea, Stage, World } from "../preview.ts";

const text = (key: string, ...args: string[]): Text => ({ key, args });
const ok = [text("app.ok")];

const lines = [
  "Save profile  default",
  "Engine  C:\\Games\\jaxe\\bin\\jaxe.exe",
  "Game SHA-256  5E884898DA28047151D0E56F8DC6292773603D0D6AABBDD62A11EF721D1542D8",
  'Command  run "C:\\Games\\Vice\\game.exe" --execute --console series-x --',
  "High end | FSR Quality at 1440p, FSR 2x frame generation, 60 fps",
  "",
  "Game settings",
  "anti_lag = on",
  "frame_gen = fsr 3.1 2x",
  "frame_rate = 60",
  "reflection_quality = high",
  "resolution = 2560x1440",
  "upscaler_mode = quality",
  "",
  "Engine switches",
  "[launcher] JAXE_CACHE_DIR=C:\\Games\\jaxe\\cache",
  "[launcher] JAXE_DATA_DIR=C:\\Games\\jaxe\\data",
  "[launcher] JAXE_FRAME_GENERATION=2x",
  "[launcher] JAXE_FRAME_GENERATOR=fsr",
  "[launcher] JAXE_FSR_PATH=C:\\Games\\jaxe\\bin\\fsr",
  "[advanced] JAXE_PRELOAD_THREADS=12",
  "[launcher] JAXE_SHADER_OPT=2",
  "[launcher] JAXE_UPSCALER=fsr",
];

let running = false;

async function play(stage: Stage, world: World): Promise<void> {
  for (let i = 0; i <= 20; i++) {
    stage.step(text("app.download", "XeSS 3.0.2"), i / 20);
    await stage.pause(80);
  }
  await stage.ask({ kind: "info", lines: [text("app.previewOnly")], buttons: ok });
  // The window stays, so that the running look can be seen: Play again ends it.
  running = !running;
  world.fact("game", { folder: "ok", running, since: running ? Date.now() : null });
}

const reviewed = (name: string) => (_: null, world: World) =>
  world.job(name, async (stage) => {
    const answer = await stage.ask({
      kind: "listing",
      lines: [text("tool.Preview Launch"), text("start.lines", lines.join("\n"))],
      buttons: [text("preview.play"), text("tk.cancel")],
    });
    if (answer === 0) await play(stage, world);
  });

export const preview: PreviewArea = {
  facts: { game: { folder: "ok", running: false, since: null } },
  actions: {
    play: (_: null, world) => world.job("start.play", (stage) => play(stage, world)),
    preview: reviewed("start.preview"),
    resume: reviewed("start.resume"),
    sync: () => null,
  },
};
