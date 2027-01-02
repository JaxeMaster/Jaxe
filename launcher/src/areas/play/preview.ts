import type { Question } from "../../bridge/types.ts";
import type { Text } from "../../state/i18n.ts";
import { rows } from "../../state/schema.ts";
import type { PreviewArea, World } from "../preview.ts";
import type { GameFolder, PlayStatus, Series, Setup } from "./facts.ts";

const text = (key: string, ...args: (string | Text)[]): Text => ({ key, args });
const message = (kind: Question["kind"], line: Text): Question => ({ kind, lines: [line], buttons: [text("app.ok")] });

const own: Series = "RX 9000";
const gigabyte = 2 ** 30;

const folder: GameFolder = { state: "ok", path: "C:\\Games\\Night Drive", exe: "Game.exe", id: "4A3B2C1D" };

const status: PlayStatus = {
  measured: true,
  cache: { shaders: 1.42 * gigabyte, pipelines: 0.31 * gigabyte, dstorage: 6.8 * gigabyte, other: 52_300 },
  dll: 2,
  luau: 1,
  modsOff: false,
  menuOff: false,
  saves: null,
};

let setups: Setup[] = [
  { full: true, name: "Quiet evening", saved: "2026-12-20T21:14:00", profile: "Auto" },
  { full: true, name: null, saved: "2026-12-02T18:03:00", profile: "RX 9000" },
  ...[3, 4, 5].map(() => ({ full: false, name: null, saved: null, profile: "" })),
];
const kept = new Map<number, Record<string, string>>([[1, { Console: "Series S", FrameGen: "Off" }], [2, { Resolution: "4K" }]]);

function set(world: World, slot: number, changes: Partial<Setup>): void {
  setups = setups.map((setup, i) => (i === slot - 1 ? { ...setup, ...changes } : setup));
  world.fact("setups", setups);
}

export const preview: PreviewArea = {
  facts: {
    gameFolder: folder,
    playProfile: { picked: own, own, polaris: false, low: false, small: false },
    playStatus: status,
    setups,
    lastSession: { session: { when: "2026-12-23T20:41:00", minutes: 73, avg: 88, busy: 71, freezes: 0, hitches: 6 } },
  },
  actions: {
    browse: (_, world) =>
      world.job("play.browse", async (stage) => {
        await stage.pause(300);
        world.fact("gameFolder", folder);
        world.fact("game", { folder: "ok", running: false, since: null });
      }),
    openGame: () => message("info", text("app.previewOnly")),
    openSaves: (_, world) =>
      world.job("play.openSaves", async (stage) => {
        await stage.ask(message("info", text("play.noData", "C:\\Users\\Player\\AppData\\Local\\jaxe\\data\\4A3B2C1D")));
      }),
    profile: ({ series }: { series: Series }, world) => {
      const reset = [...rows.values()].filter(({ row }) => row.choices.includes("Profile")).map(({ row }) => [row.key, "Profile"]);
      world.change({ ...Object.fromEntries(reset), Profile: series });
    },
    saveSlot: ({ slot }: { slot: number }, world) => {
      const { Theme: _theme, Language: _language, AutoHideHelp: _help, ...values } = world.values;
      kept.set(slot, values);
      set(world, slot, { full: true, saved: "2026-12-24T18:30:00", profile: world.values.Profile ?? "Auto" });
    },
    loadSlot: ({ slot }: { slot: number }, world) => world.change(kept.get(slot) ?? {}),
    renameSlot: ({ slot, name }: { slot: number; name: string }, world) => set(world, slot, { name: name || null }),
    look: ({ again }: { again: boolean }, world) => {
      if (!again) return;
      world.fact("playStatus", { ...status, measured: false, cache: null });
      setTimeout(() => world.fact("playStatus", status), 900);
    },
  },
  refresh: (world) => {
    const picked = (["RX 9000", "RX 7000", "RX 6000", "Other"] as const).find((series) => series === world.values.Profile) ?? own;
    world.fact("playProfile", { picked, own, polaris: false, low: false, small: false });
  },
};
