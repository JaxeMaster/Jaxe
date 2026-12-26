import type { Refusal } from "../../bridge/types.ts";
import type { PreviewArea } from "../preview.ts";
import "./facts.ts";

const text = (key: string, ...args: string[]) => ({ key, args });

export const preview: PreviewArea = {
  facts: { tester: { loggedIn: false, earlier: false, name: null } },
  actions: {
    save: (_, world) =>
      world.job("reports.save", async (stage) => {
        stage.step(text("reports.packing"));
        await stage.pause(900);
        const lines = [text("reports.attachShare", "412"), text("reports.file", "jaxe-share-20261224-180000.zip"), text("reports.keepFull"), text("reports.file", "jaxe-logs-20261224-180000.zip")];
        await stage.ask({ kind: "info", lines, buttons: [text("app.ok")] });
      }),
    open: () => {
      throw { kind: "failed", lines: [text("app.previewOnly")] } satisfies Refusal;
    },
    feedback: (_, world) =>
      world.job("reports.feedback", async (stage) => {
        stage.step(text("reports.sendingFeedback"));
        await stage.pause(1200);
        return text("msg.reportSent");
      }),
    login: (_, world) =>
      world.job("reports.login", async (stage) => {
        stage.step(text("reports.loginWait"));
        await stage.pause(3000);
        stage.step(text("reports.loginCheck"));
        await stage.pause(600);
        world.fact("tester", { loggedIn: true, earlier: false, name: "ExampleTester#1234" });
        return text("reports.loginDone", "ExampleTester#1234");
      }),
    logout: (_, world) =>
      world.job("reports.logout", async (stage) => {
        stage.step(text("reports.logoutStep"));
        await stage.pause(500);
        world.fact("tester", { loggedIn: false, earlier: false, name: null });
        return text("reports.logoutDone");
      }),
  },
};
