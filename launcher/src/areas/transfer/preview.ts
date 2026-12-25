import { defaults } from "../../state/schema.ts";
import type { Text } from "../../state/i18n.ts";
import type { PreviewArea, Stage } from "../preview.ts";

const text = (key: string, ...args: (string | Text)[]): Text => ({ key, args });
const yesNo = [text("ui.btn.Yes"), text("ui.btn.No")];
const tell = (stage: Stage, ...lines: Text[]) => stage.ask({ kind: "info", lines, buttons: [text("app.ok")] });

export const preview: PreviewArea = {
  actions: {
    export: () => text("transfer.saved", "C:\\Games\\my-settings.jaxe.ini"),
    shortcut: () => text("transfer.shortcutMade"),
    import: (_, world) =>
      world.job("transfer.import", async (stage) => {
        await stage.pause(300);
        world.change({ Resolution: "1440p", Ultrawide: "Off" });
        return text("transfer.loaded", "118");
      }),
    exportBindings: (_, world) => world.job("transfer.exportBindings", async (stage) => void (await tell(stage, text("bindings.done")))),
    importBindings: (_, world) =>
      world.job("transfer.importBindings", async (stage) => {
        const saved = "Previous bindings saved to C:\\Games\\jaxe\\bin\\bindings-backup-20261224-180000.ini";
        await tell(stage, text("bindings.done"), text("transfer.engine", saved));
      }),
    profile: (_, world) =>
      world.job("transfer.profile", async (stage) => {
        const label = text("tool.Portable Profile");
        const lines = [label, text("tooldesc.Portable Profile")];
        const answer = await stage.ask({ kind: "question", lines, buttons: [text("portable.out"), text("portable.in"), text("ui.btn.Cancel")] });
        if (answer !== 0 && answer !== 1) stage.cancel();
        if (answer === 1 && (await stage.ask({ kind: "warning", lines: [text("portable.confirm")], buttons: yesNo })) !== 0) stage.cancel();
        await stage.pause(400);
        await tell(stage, text("transfer.done", label, answer === 0 ? "C:\\Games\\my-setup.jaxeprofile" : "C:\\Games\\jaxe\\profile-backups\\0f3a"));
      }),
    reset: (_, world) =>
      world.job("transfer.reset", async (stage) => {
        if ((await stage.ask({ kind: "question", lines: [text("msg.resetAll")], buttons: yesNo })) !== 0) stage.cancel();
        const { Theme, Language, ...rest } = defaults;
        world.change(rest);
        return text("msg.resetAllDone");
      }),
  },
};
