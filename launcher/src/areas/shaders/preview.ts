import type { Refusal } from "../../bridge/types.ts";
import type { Text } from "../../state/i18n.ts";
import type { PreviewArea, Stage } from "../preview.ts";
import "./facts.ts";
import type { Group } from "./storage.ts";

const text = (key: string, ...args: (string | Text)[]): Text => ({ key, args });
const tell = (stage: Stage, line: Text) => stage.ask({ kind: "info", lines: [line], buttons: [text("app.ok")] });

let groups: Group[] = [
  { id: 0, name: "pipelines\\blobs", bytes: 1_912_602_624, count: 41_873, safe: true },
  { id: 1, name: "shaders", bytes: 743_178_240, count: 18_240, safe: true },
  { id: 2, name: "dstorage", bytes: 12_884_901_888, count: 2, safe: true },
  { id: 3, name: "images", bytes: 98_304_000, count: 4, safe: false },
];

async function steps(stage: Stage, step: Text, count = 12): Promise<void> {
  for (let i = 1; i <= count; i++) {
    stage.step(step, i / count);
    await stage.pause(150);
  }
}

/** What the engine answers after it changed the shader pack. */
async function activePack(stage: Stage, tool: string, pack: string): Promise<Text> {
  stage.step(text(tool));
  await stage.pause(900);
  return text("transfer.engine", `Active shader pack ${pack}`);
}

export const preview: PreviewArea = {
  facts: { shaders: { rx6000: false } },
  actions: {
    inventory: () => groups,
    compile: (_, world) =>
      world.job("shaders.compile", async (stage) => {
        stage.step(text("ui.compileTitle"));
        await stage.pause(700);
        for (const [title, all] of [["Translating shaders", 9120], ["Compiling pipelines", 21_440]] as const) {
          for (let i = 1; i <= 10; i++) {
            stage.step(text("transfer.engine", `${title} ${(all / 10) * i} / ${all}  ETA ${11 - i}s | 12 workers, driver calls ${i % 4}/8`), i / 10);
            await stage.pause(260);
          }
        }
        await tell(stage, text("msg.shaderReady"));
      }),
    archive: (_, world) =>
      world.job("shaders.archive", async (stage) => {
        const lines = [text("tool.Shader Archive"), text("tooldesc.Shader Archive")];
        const answer = await stage.ask({ kind: "question", lines, buttons: [text("portable.out"), text("portable.in"), text("ui.btn.Cancel")] });
        if (answer !== 0 && answer !== 1) stage.cancel();
        const isOwn = { kind: "warning" as const, lines: [text("portable.confirm")], buttons: [text("ui.btn.Yes"), text("ui.btn.No")] };
        if (answer === 1 && (await stage.ask(isOwn)) !== 0) stage.cancel();
        await steps(stage, text("tool.Shader Archive"));
        await tell(stage, text("shaders.archived", text("tool.Shader Archive"), "18240"));
      }),
    update: (_, world) =>
      world.job("shaders.update", async (stage) => {
        stage.step(text("tool.Update Shaders"));
        await stage.pause(700);
        const lines = [text("shaders.install", "jaxe-shaders-v1.4.zip")];
        if ((await stage.ask({ kind: "question", lines, buttons: [text("ui.btn.Yes"), text("ui.btn.No")] })) !== 0) stage.cancel();
        await steps(stage, text("app.download", "jaxe-shaders-v1.4.zip"));
        return activePack(stage, "tool.Update Shaders", "1.4");
      }),
    install: (_, world) => world.job("shaders.install", (stage) => activePack(stage, "tool.Install Local Shaders", "local")),
    rollback: (_, world) => world.job("shaders.rollback", (stage) => activePack(stage, "tool.Roll Back Shaders", "1.3")),
    recycle: ({ group }: { group: number }, world) =>
      world.job("shaders.recycle", async (stage) => {
        const found = groups.find(({ id }) => id === group);
        if (!found?.safe) throw { kind: "failed", lines: [text("shaders.notOurs")] } satisfies Refusal;
        const lines = [text("shaders.recycle", `C:\\Games\\jaxe-cache\\${found.name}`)];
        if ((await stage.ask({ kind: "warning", lines, buttons: [text("ui.btn.Yes"), text("ui.btn.No")] })) !== 0) stage.cancel();
        await stage.pause(400);
        groups = groups.filter(({ id }) => id !== group);
      }),
    repair: (_, world) =>
      world.job("shaders.repair", async (stage) => {
        stage.step(text("tool.Repair Pipelines"));
        await stage.pause(1500);
        await tell(stage, text("msg.repairDone", "41873", "2", "0"));
      }),
    reset: (_, world) =>
      world.job("shaders.reset", async (stage) => {
        stage.step(text("tool.Fix Shaders"));
        await stage.pause(800);
        await tell(stage, text("msg.shaderReset", "C:\\Games\\jaxe-cache-old-20261224-180000"));
      }),
    folder: (_, world) =>
      world.job("shaders.folder", async (stage) => {
        await steps(stage, text("shaders.moving"), 16);
        await tell(stage, text("msg.cacheMoved", "D:\\Games\\jaxe-cache"));
      }),
  },
};
