import { schema } from "../state/schema.ts";
import { cssValue, groups, tokens } from "./tokens.ts";

/** A theme of the player's: what its file has. Everything it leaves out comes from the base theme and the defaults. */
export interface CustomTheme {
  name: string;
  author?: string;
  /** The built-in theme it starts from. */
  base: string;
  css?: string;
  /** By the groups and tokens of schema/theme.json. */
  [group: string]: unknown;
}

const LONGEST_CSS = 256 * 1024;

const named = (name: string) => schema.themes.find((theme) => theme.name.toLowerCase() === name.toLowerCase());

/** The theme with this name, Red for an unknown one. */
export const themeOf = (name: string) => named(name) ?? named("Red")!;

/** What the window shows with this theme, by token: the thirteen colours of the base, and what the theme itself sets. */
function valuesOf(colors: Record<string, string>, custom?: CustomTheme): Map<string, string> {
  const base = new Map(Object.entries(colors).map(([role, color]) => [role.toLowerCase(), color]));
  const values = new Map<string, string>();
  for (const group of groups) {
    const given = custom?.[group.id];
    const own = typeof given === "object" && given !== null ? (given as Record<string, unknown>) : {};
    for (const token of group.tokens) {
      const value = (Object.hasOwn(own, token.id) ? cssValue(token, own[token.id]) : undefined) ?? base.get(token.id.toLowerCase());
      if (value !== undefined) values.set(token.id, value);
    }
  }
  return values;
}

/**
 * The content security policy allows no <style>, but these, and nothing in them can load from the network. They count
 * after our own styles. In the contrast themes of Windows the css of a theme does not count at all: there the system's
 * look goes first. `moving` and `still` have the same css, but `still` has nothing in it that moves.
 */
function makeSheets() {
  const make = (media = "") => new CSSStyleSheet({ media });
  const css = (motion: string) => make(`(not (forced-colors: active)) and (prefers-reduced-motion: ${motion})`);
  const all = { image: make(), moving: css("no-preference"), still: css("reduce") };
  document.adoptedStyleSheets.push(all.image, all.moving, all.still);
  return all;
}

let made: ReturnType<typeof makeSheets> | undefined;
const sheets = () => (made ??= makeSheets());

const MOVES = /^(-webkit-)?(animation|transition)|^scroll-behavior$/;

/** Takes out what moves something. A rule against it could lose to the theme's own, by its layer or on a ::marker. */
function calm(rules: CSSRuleList): void {
  for (const rule of rules as Iterable<CSSRule & { style?: CSSStyleDeclaration; cssRules?: CSSRuleList }>) {
    for (const name of [...(rule.style ?? [])]) if (MOVES.test(name)) rule.style!.removeProperty(name);
    if (rule.cssRules) calm(rule.cssRules);
  }
}

function applyCss(css: string, still: boolean): void {
  if (!css && !made) return;
  const all = sheets();
  all.moving.replaceSync(css);
  all.still.replaceSync(css);
  calm(all.still.cssRules);
  if (still) calm(all.moving.cssRules);
}

let shown = new Map<string, string>();
let shownCss = "";

/**
 * Shows a built-in theme, or one of the player's. Everything the theme before had set goes away, and values that do not
 * fit the catalogue are left out. Variables go on :root, where styles/theme.css has the defaults, and layout choices on
 * <html> as attributes. The image is in a style sheet, because Chromium ignores a variable with more than two million
 * characters.
 */
export function applyTheme(name: string, custom?: CustomTheme): void {
  const root = document.documentElement;
  const values = valuesOf(themeOf(custom ? String(custom.base) : name).colors, custom);
  for (const token of tokens) {
    const value = values.get(token.id);
    // Setting a large image again takes a tenth of a second.
    if (value === shown.get(token.id)) continue;
    if (token.type === "image") sheets().image.replaceSync(value === undefined ? "" : `body::after { background-image: ${value} }`);
    else if (token.var) {
      if (value === undefined) root.style.removeProperty(token.var);
      else root.style.setProperty(token.var, value);
    } else if (value === undefined) root.removeAttribute(token.attr!);
    else root.setAttribute(token.attr!, value);
  }
  root.toggleAttribute("data-background", groups.find(({ id }) => id === "background")!.tokens.some(({ id }) => values.has(id)));
  const css = typeof custom?.css === "string" && custom.css.length <= LONGEST_CSS ? custom.css : "";
  const still = values.get("animations") === "off";
  if (css !== shownCss || still !== (shown.get("animations") === "off")) applyCss(css, still);
  shownCss = css;
  shown = values;
}
