import type { Question } from "../../bridge/types.ts";
import type { Text } from "../../state/i18n.ts";
import type { PreviewArea } from "../preview.ts";
import type { Drive } from "./drives.ts";
import type { Rebar } from "./facts.ts";

const text = (key: string, ...args: (string | Text)[]): Text => ({ key, args });
const said = (...lines: Text[]): Question => ({ kind: "info", lines, buttons: [text("app.ok")] });

const drives: Drive[] = [
  { id: "C:", name: "C: (Windows)", freeGb: 212, windows: true },
  { id: "D:", name: "D: Games", freeGb: 1204, windows: false },
];

const rebar: Rebar = {
  state: "full",
  label: text("hardware.rebar", text("hardware.full")),
  tone: "good",
  tip: [
    text("hardware.tipGpu", "AMD Radeon RX 9070 XT", text("hardware.typeDedicated")),
    text("hardware.tipVisible", "16304"),
    text("hardware.tipDedicated", "16304"),
    text("hardware.windowsBuild", "Windows 11 Pro 24H2", "26100"),
    text("hardware.boot", text("hardware.bootUefi")),
    text("hardware.driver", "32.0.21030.2001", text("hardware.dateDays", "2026-11-20", "34")),
  ],
  notice: [],
  firmware: null,
  oldDriver: false,
  uploads: text("hardware.uploadsSupported"),
  uploadsWarn: false,
  action: text("hardware.actionSupported"),
  meaning: text("hardware.meaningFull"),
  guide: text("hardware.guideAmd"),
  hasDrivers: true,
};

export const preview: PreviewArea = {
  facts: {
    hardware: {
      gpu: "AMD Radeon RX 9070 XT",
      generation: "RDNA4",
      isAmd: true,
      driver: "32.0.21030.2001",
      vramGb: 16,
      classicVramGb: null,
      ramGb: 32,
      ramNotice: null,
      threads: 16,
      cpu: "AMD Ryzen 7 9800X3D 8-Core Processor",
    },
    rebar,
    screen: { width: 2560, height: 1440 },
    engine: { old: false, lens: true, flare: true },
  },
  actions: {
    detect: (_, world) =>
      world.job("hardware.detect", async (stage) => {
        const buttons = [text("ui.btn.Yes"), text("ui.btn.No")];
        if ((await stage.ask({ kind: "question", lines: [text("ui.confirmDetect")], buttons })) !== 0) return;
        world.change({ ProfileRules: "Updated", Profile: "Auto", Console: "Profile", Resolution: "Profile", Upscaler: "Profile", UpscaleQuality: "Profile", FrameGen: "Off", D_texture_detail: "Profile" });
        await stage.ask(said(text("hardware.line", "Radeon RX 9070 XT, Series X, 1440p")));
      }),
    probe: (_, world) => {
      // Null while the check runs.
      world.fact("rebar", null!);
      setTimeout(() => world.fact("rebar", rebar), 1500);
    },
    open: () => {},
    drives: () => drives,
    pageFile: (id: string, world) =>
      world.job("hardware.pageFile", async (stage) => {
        stage.step(text("hardware.pageAsk"));
        await stage.pause(1500);
        stage.step(text("hardware.pageStep"));
        await stage.pause(1500);
        await stage.ask(said(text("hardware.pageDone", id)));
      }),
  },
};
