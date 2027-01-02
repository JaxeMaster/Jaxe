import type { Text } from "../../state/i18n.ts";
import type { PreviewArea, Stage, World } from "../preview.ts";
import type { Notes, ReleaseItem, Releases } from "./facts.ts";

const text = (key: string, ...args: (string | Text)[]): Text => ({ key, args });
// The version the preview says it is.
const INSTALLED = "2026.12.24.1";
const NEWEST = "2027.1.18.1";

const item = (id: string, day: string, mib: number, age: ReleaseItem["age"]): ReleaseItem => ({ id, day, size: Math.round(mib * 1048576), age });
const pages: ReleaseItem[][] = [
  [item(NEWEST, "2027-01-18", 98.4, "newer"), item("2027.1.12.2", "2027-01-12", 97.9, "newer"), item("2027.1.4.1", "2027-01-04", 97.1, "newer"), item(INSTALLED, "2026-12-24", 92.6, "same"), item("2026.12.20.1", "2026-12-20", 91.8, "older")],
  [item("2026.12.15.3", "2026-12-15", 91.8, "older"), item("2026.12.11.2", "2026-12-11", 88.2, "older")],
];

const notes = `Use **Auto** for the engine unless you had a reason to pick one. If you set \`JAXE_SAMPLE_FIX=0\`, remove it and restart.

## Sample fixes ([#12](<https://example.com/12>), [#15](<https://example.com/15>))

- **Look at the water.** Reflections no longer flicker while the camera turns.
  They cost the same as before.
- **Watch for stutter.** Shaders are prepared before the game starts.
  - The first start takes a few minutes.

## Sample measurements

| | Average | 1% low |
|---|---|---|
| **After** | **66.4 fps** | 42.8 fps |
| Before | 63.1 fps | 40.2 fps |

## Update

1. Close the game.
2. Use **Tools → Check Updates**.
`;

const state: Releases = { loading: false, error: null, more: false, local: null, list: [] };
let loaded = 0;

function load(want: "any" | "new" | "older", world: World): null {
  const page = want === "older" ? loaded : 0;
  if (state.loading || (want === "any" && loaded) || !pages[page]) return null;
  const tell = (change: Partial<Releases>) => world.fact("releases", structuredClone(Object.assign(state, change)));
  tell({ loading: true, error: null });
  setTimeout(() => {
    loaded = page + 1;
    tell({ loading: false, more: loaded < pages.length, list: pages.slice(0, loaded).flat() });
  }, 500);
  return null;
}

async function install(id: string, { step, pause }: Stage): Promise<void> {
  const file = `jaxe-v${id}.zip`;
  for (let part = 0; part <= 1; part += 0.05) {
    step(text("app.download", file), part);
    await pause(90);
  }
  for (const key of ["updates.unpacking", "updates.replacing", "updates.restarting"]) {
    step(text(key));
    await pause(700);
  }
  // Here the launcher closes and the new one opens.
  throw { kind: "failed", lines: [text("app.previewOnly")] };
}

const yesNo = [text("ui.btn.Yes"), text("ui.btn.No")];

export const preview: PreviewArea = {
  actions: {
    releases: (want: "any" | "new" | "older", world) => load(want, world),
    notes: (id: string): Notes => ({ title: `Sample release  (v${id})`, day: state.list.find((release) => release.id === id)?.day ?? null, text: id === "2026.12.11.2" ? "" : notes }),
    open: () => {
      throw { kind: "unknown" };
    },
    install: (id: string, world) =>
      world.job("updates.install", async (stage) => {
        const older = state.list.find((release) => release.id === id)?.age === "older";
        const lines = [text("release.confirm", INSTALLED, id), ...(older ? [text("release.olderHint")] : [])];
        if ((await stage.ask({ kind: "question", lines, buttons: yesNo })) === 0) await install(id, stage);
      }),
    check: (_: null, world) =>
      world.job("updates.check", async (stage) => {
        stage.step(text("updates.checking"));
        await stage.pause(900);
        const lines = [text("updates.newVersion", NEWEST, INSTALLED), text("updates.stays")];
        if ((await stage.ask({ kind: "question", lines, buttons: yesNo })) === 0) await install(NEWEST, stage);
      }),
  },
};
