import type { Refusal } from "../../bridge/types.ts";
import type { Text } from "../../state/i18n.ts";
import type { PreviewArea, Stage, World } from "../preview.ts";
import type { PackageId, Packages } from "./facts.ts";

const text = (key: string, ...args: Text["args"]): Text => ({ key, args });

let packages: Packages = {
  suite: { installed: false, version: "", newest: "0.3.5.8.32" },
  mochi: { installed: false, version: "", newest: "0.1.1" },
  launcher: { installed: false, version: "", newest: "0.3.5.144" },
  xess: { installed: true, version: "3.0.2", newest: "3.0.2" },
  anr: { installed: false, version: "", newest: "V.B20" },
};

const names: Record<PackageId, string> = { suite: "AMD-NR Suite", mochi: "Mochi", launcher: "AMD-NR Launcher", xess: "Intel XeSS", anr: "Apex ANR FG" };

async function download(id: PackageId, stage: Stage, world: World): Promise<void> {
  for (let part = 0; part <= 1; part += 0.05) {
    stage.step(text("app.download", names[id]), part);
    await stage.pause(120);
  }
  packages = { ...packages, [id]: { ...packages[id], installed: true, version: packages[id].newest } };
  world.fact("neural", packages);
}

const tool = (id: PackageId, ready: string) => (_: never, world: World) =>
  world.job(`neural.${id}`, async (stage) => {
    await download(id, stage, world);
    await stage.ask({ kind: "info", lines: [text(ready)], buttons: [text("app.ok")] });
  });

export const preview: PreviewArea = {
  facts: { neural: packages },
  actions: {
    look: () => {},
    folder: () => {},
    install: ({ id }: { id: PackageId }, world) => {
      if (!(id in packages)) throw { kind: "unknown" } satisfies Refusal;
      return world.job("neural.install", async (stage) => {
        // It is opened when it is there.
        if (id !== "launcher" || !packages.launcher.installed) await download(id, stage, world);
      });
    },
    needed: (_: never, world) =>
      world.job("neural.needed", async (stage) => {
        for (const id of ["suite", "mochi", "xess"] as const) if (!packages[id].installed) await download(id, stage, world);
      }),
    xess: tool("xess", "neural.xessReady"),
    anr: tool("anr", "neural.anrReady"),
  },
};
