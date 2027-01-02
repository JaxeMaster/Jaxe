import type { Refusal } from "../../bridge/types.ts";
import type { Text } from "../../state/i18n.ts";
import type { PreviewArea, Stage, World } from "../preview.ts";
import type { ProfileChange, Profiles } from "./profiles.ts";
import type { Sources, StorySlot } from "./sources.ts";

const text = (key: string, ...args: (string | Text)[]): Text => ({ key, args });
const failed = (key: string): Refusal => ({ kind: "failed", lines: [text(key)] });
const data = "C:\\Users\\Player\\AppData";

let active = "default";
let ids = 0;
const profiles = [
  { id: "default", name: "Default" },
  { id: "a", name: "Second story" },
];

const story = (slot: string, title?: string, percent = 0, saved = ""): StorySlot => ({
  slot,
  about: title === undefined ? null : { title, percent, saved, autosave: slot === "SARC0015" },
});
const auto = story("SARC0015", "(Autosave) Company Cars", 70.3, "2026-12-24 19:31");
const first = story("SARC0001", "Gone Fishing", 3, "2026-12-20 16:12");
const others: Sources["items"] = [
  {
    name: "ReVIctory",
    date: "2026-12-21 22:14:06",
    slots: "SARC0001, SARC0002, SARC0015",
    story: [story("SARC0001", "Unwanted Attention", 5.9, "2026-12-19 20:48"), story("SARC0002"), story("SARC0015", "(Autosave) The End of the Road", 100, "2026-12-21 22:14")],
    path: `${data}\\Local\\revictory\\data\\7952987A\\saves`,
  },
  { name: "Old install", date: "2026-11-30 18:02:51", slots: "SARC0001", story: [story("SARC0001")], path: "C:\\Games\\Old install\\data\\7952987A\\saves" },
];
const backups: Sources["items"] = [
  {
    name: text("saves.beforeLaunch"),
    date: "2026-12-24 19:40:12",
    slots: "SARC0001, SARC0015",
    story: [story("SARC0001", "South Leonida Real Estate, the long way round and back agai…", 72.3, "2026-12-23 21:02"), auto],
    path: `${data}\\Local\\jaxe\\backups\\7952987A\\auto\\save-20261224-194012-087\\saves`,
  },
  {
    name: text("saves.beforeLaunch"),
    date: "2026-12-23 21:05:44",
    slots: "SARC0001, SARC0015",
    story: [first, story("SARC0015", "(Autosave) Gone Fishing", 3, "2026-12-23 20:58")],
    path: `${data}\\Local\\jaxe\\backups\\7952987A\\auto\\save-20261223-210544-512\\saves`,
  },
  { name: text("saves.beforeImport"), date: "2026-12-20 16:31:09", slots: "SARC0001", story: [first], path: `${data}\\Local\\jaxe\\backups\\7952987A\\save-20261220-163109-240\\saves` },
];
let restoring = false;

const yes = async (stage: Stage, question: Text) =>
  (await stage.ask({ kind: "question", lines: [question], buttons: [text("ui.btn.Yes"), text("ui.btn.No")] })) === 0;

/** Copies for a moment and says how it went. */
async function bring(stage: Stage, done: string): Promise<void> {
  for (let part = 0; part <= 10; part++) {
    stage.step(text("saves.copying"), part / 10);
    await stage.pause(120);
  }
  const backup = `${data}\\Local\\jaxe\\backups\\7952987A\\save-20261224-201500-318`;
  await stage.ask({ kind: "info", lines: [text(done), text("saves.previous", backup)], buttons: [text("app.ok")] });
}

const importing = (name: string, question?: Text) => (_: never, world: World) =>
  world.job(name, async (stage) => {
    if (!question || (await yes(stage, question))) await bring(stage, "saves.imported");
  });

export const preview: PreviewArea = {
  actions: {
    profiles: (): Profiles => ({ active, profiles: [...profiles], problem: null }),
    profile: ({ what, id, name }: ProfileChange, world) =>
      world.job("saves.profile", async () => {
        const own = name.trim();
        if (what !== "select") {
          if (!/^[\p{L}\p{N} _.-]{1,24}$/u.test(own)) throw failed("saves.nameRule");
          if (profiles.some((p) => p.id !== (what === "rename" && id) && p.name.toLowerCase() === own.toLowerCase())) throw failed("saves.nameUsed");
        }
        const picked = profiles.find((p) => p.id === id);
        if (what === "rename") {
          if (!picked || id === "default") throw failed("saves.renameDefault");
          picked.name = own;
        }
        if (what === "new" || what === "copy") profiles.push({ id: (active = `new-${++ids}`), name: own });
        else active = id;
        return text("saves.nowActive", profiles.find((p) => p.id === active)!.name);
      }),
    sources: ({ restore }: { restore: boolean }): Sources => {
      restoring = restore;
      return { list: 1, items: restore ? backups : others };
    },
    import: ({ item }: { item: number }, world) =>
      world.job("saves.import", async (stage) => {
        const { path } = (restoring ? backups : others)[item]!;
        if (await yes(stage, text(restoring ? "save.restoreConfirm" : "save.importConfirm", path))) await bring(stage, restoring ? "saves.restored" : "saves.imported");
      }),
    browse: importing("saves.browse", text("save.importConfirm", "C:\\Games\\Saves")),
    folder: importing("saves.folder"),
    file: importing("saves.file"),
    preset: importing("saves.preset", text("saves.presetConfirm", "Story 70 percent")),
    resetGame: (_: never, world) =>
      world.job("saves.resetGame", async (stage) => {
        await stage.ask({ kind: "info", lines: [text("saves.gameReset")], buttons: [text("app.ok")] });
      }),
  },
};
