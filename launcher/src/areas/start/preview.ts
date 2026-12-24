import type { PreviewArea } from "../preview.ts";

export const preview: PreviewArea = {
  facts: { game: { folder: "ok", running: false, since: null } },
  actions: {
    play: (_: null, world) =>
      world.job("start.play", async (stage) => {
        for (let i = 0; i <= 20; i++) {
          stage.step({ key: "app.download", args: ["XeSS 3.0.1"] }, i / 20);
          await stage.pause(80);
        }
        await stage.ask({ kind: "info", lines: [{ key: "app.previewOnly", args: [] }], buttons: [{ key: "app.ok", args: [] }] });
      }),
  },
};
