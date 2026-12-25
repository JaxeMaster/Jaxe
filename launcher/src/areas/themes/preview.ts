// Two sample themes, kept in memory, and stand-ins for what src-tauri/src/themes does with files.
import type { Text } from "../../state/i18n.ts";
import type { CustomTheme, Look } from "../../theme/theme.ts";
import type { PreviewArea, World } from "../preview.ts";
import type { Themes } from "./facts.ts";

const text = (key: string, ...args: string[]): Text => ({ key, args });
const refuse = (...lines: Text[]) => ({ kind: "failed", lines });

const files = new Map<string, CustomTheme>([
  [
    "Neon Harbour",
    {
      name: "Neon Harbour",
      author: "Sample",
      base: "Midnight",
      colors: { bg: "#0b1020", side: "#0a0d1a", surface: "#141b33", accent: "#28d7fe", accent2: "#b06cff" },
      background: { gradient: "linear-gradient(160deg, #0b1020, #1a1038 60%, #0b2a3a)", cardOpacity: 0.7, sidebarOpacity: 0.6, dockOpacity: 0.7 },
      shape: { cardRadius: 18 },
      css: ".nav-item {\n  letter-spacing: 0.02em;\n}\n",
    },
  ],
  ["Paper Lantern", { name: "Paper Lantern", base: "Gold", colors: { accent: "#ff9d5c", accentFg: "#1d1206" }, text: { font: "Georgia", size: 14 } }],
]);
/** The css and layout the player said yes to. */
const kept = new Set<string>();
let look: Look = "redline";
let active: string | null = null;
let trial: { id: string; number: number; seconds: number } | null = null;
let trials = 0;

const risk = ({ css, layout }: CustomTheme) => (css || layout ? JSON.stringify([css, layout]) : "");
const colorOf = (theme: CustomTheme, name: string) => (theme.colors as Record<string, string> | undefined)?.[name] ?? null;

function known(): Themes {
  const shown = trial?.id ?? active;
  return {
    look,
    list: [...files].map(([id, theme]) => ({
      id,
      name: theme.name,
      author: theme.author ?? "",
      base: theme.base,
      hasCss: Boolean(theme.css),
      accent: colorOf(theme, "accent"),
      bg: colorOf(theme, "bg"),
      problem: null,
      notes: [],
    })),
    active,
    trial,
    theme: shown === null ? null : (files.get(shown) ?? null),
  };
}

const tell = (world: World) => world.fact("themes", known());

function find(id: string): CustomTheme {
  const theme = files.get(id);
  if (!theme) throw refuse(text("themes.gone"));
  return theme;
}

function turnOn(id: string, world: World): boolean {
  const theme = find(id);
  const asks = risk(theme) !== "" && !kept.has(risk(theme));
  if (asks) {
    const number = ++trials;
    trial = { id, number, seconds: 15 };
    setTimeout(() => back(number, world), 31_000);
  } else {
    trial = null;
    active = id;
    world.change({ Theme: theme.base });
  }
  tell(world);
  return asks;
}

function back(number: number, world: World): void {
  if (trial?.number !== number) return;
  if (trial.id === active) active = null;
  trial = null;
  tell(world);
}

function turnOff(world: World): void {
  active = trial = null;
  tell(world);
}

function add(theme: CustomTheme): string {
  let id = theme.name;
  for (let n = 2; files.has(id); n++) id = `${theme.name} ${n}`;
  files.set(id, theme);
  return id;
}

const pause = (milliseconds: number) => new Promise((resolve) => setTimeout(resolve, milliseconds));

/** A picture for "Choose a picture", which a browser cannot take from the disk without asking. */
function picture(): string {
  const canvas = document.createElement("canvas");
  [canvas.width, canvas.height] = [1280, 720];
  const paint = canvas.getContext("2d")!;
  const sky = paint.createLinearGradient(0, 0, 0, 720);
  sky.addColorStop(0, "#1b1440");
  sky.addColorStop(0.6, "#c2476b");
  sky.addColorStop(1, "#ffb066");
  paint.fillStyle = sky;
  paint.fillRect(0, 0, 1280, 720);
  paint.fillStyle = "#120c26";
  for (let i = 0; i < 26; i++) paint.fillRect(i * 50, 720 - 90 - ((i * 73) % 170), 44, 300);
  return canvas.toDataURL("image/jpeg", 0.8);
}

export const preview: PreviewArea = {
  facts: { themes: known() },
  refresh: (world) => {
    // Another theme was picked: the own one is off, as in the launcher.
    const base = active === null ? undefined : files.get(active)?.base;
    if (base === undefined || base === world.values.Theme) return;
    active = null;
    tell(world);
  },
  actions: {
    use: ({ id }: { id: string | null }, world) => (id === null ? (turnOff(world), false) : turnOn(id, world)),
    look: ({ look: picked }: { look: Look }, world) => {
      look = picked;
      turnOff(world);
      return null;
    },
    keep: ({ number }: { number: number }, world) => {
      if (trial?.number !== number) throw refuse(text("themes.tooLate"));
      const { id } = trial;
      kept.add(risk(find(id)));
      turnOn(id, world);
      return null;
    },
    back: ({ number }: { number: number }, world) => (back(number, world), null),
    reset: (_: null, world) => (turnOff(world), null),
    read: ({ id }: { id: string }) => ({ theme: find(id), notes: [], comments: false }),
    save: async ({ id, now }: { id: string | null; now: CustomTheme }, world) => {
      await pause(120);
      const to = id !== null && files.has(id) ? id : add(now);
      files.set(to, now);
      turnOn(to, world);
      return { id: to, clashes: [], problem: null };
    },
    check: ({ css }: { css: string }) => {
      const bad = /@import|url\(\s*(?!["']?data:image\/)/i.exec(css);
      if (!bad) return null;
      const line = css.slice(0, bad.index).split("\n").length;
      const why = bad[0].startsWith("@") ? text("themes.css.rule", "@import") : text("themes.css.address", css.slice(bad.index + bad[0].length).split(/["')]/)[0]!);
      return { key: "themes.css.wrong", args: [String(line), why] } satisfies Text;
    },
    duplicate: ({ id }: { id: string }, world) => {
      const theme = find(id);
      const copy = add({ ...theme, name: `${theme.name} 2` });
      turnOn(copy, world);
      return copy;
    },
    rename: ({ id, name }: { id: string; name: string }, world) => {
      files.set(id, { ...find(id), name });
      tell(world);
      return null;
    },
    image: picture,
    folder: () => null,
    import: (_: null, world) =>
      world.job("themes.import", async (stage) => {
        const name = "Sample Import";
        const lines = [text("themes.importCss", name), text("themes.importCssAsk")];
        if ((await stage.ask({ kind: "warning", lines, buttons: [text("themes.importNo"), text("portable.in")] })) !== 1) stage.cancel();
        const id = add({ name, author: "Sample", base: "Synth", shape: { cardRadius: 0, controlRadius: 0 }, css: ".eyebrow {\n  text-transform: uppercase;\n}\n" });
        turnOn(id, world);
        return text("themes.imported", name);
      }),
    export: ({ id }: { id: string }, world) =>
      world.job("themes.export", async (stage) => {
        find(id);
        await stage.pause(200);
        return text("themes.exported", `C:\\Games\\${id}.json`);
      }),
    delete: ({ id }: { id: string }, world) =>
      world.job("themes.delete", async (stage) => {
        const { name } = find(id);
        const answer = await stage.ask({ kind: "question", lines: [text("themes.deleteAsk", name)], buttons: [text("ui.btn.Yes"), text("ui.btn.No")] });
        if (answer !== 0) stage.cancel();
        files.delete(id);
        if (active === id) active = null;
        tell(world);
        return text("themes.deleted", name);
      }),
  },
};
