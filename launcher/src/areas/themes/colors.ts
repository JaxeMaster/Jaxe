// Colours as numbers: what a browser computed, and how well a text can be read on a background.
import { startOf, type CustomTheme } from "../../theme/theme.ts";
import { tokens } from "../../theme/tokens.ts";
import { valueOf } from "./draft.ts";

/** Red, green, blue and opacity, each 0 to 1. */
type Rgba = [number, number, number, number];

/** What WCAG asks of a text of normal size. */
export const READABLE = 4.5;

export function parse(color: string): Rgba | undefined {
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i.exec(color)?.[1];
  if (hex) {
    const full = hex.length === 3 ? [...hex].map((c) => c + c).join("") : hex;
    const [red, green, blue, alpha = 1] = full.match(/../g)!.map((two) => parseInt(two, 16) / 255);
    return [red!, green!, blue!, alpha];
  }
  // As getComputedStyle writes them.
  const [, kind, inside] = /^(rgba?|color)\((.*)\)$/.exec(color) ?? [];
  if (!inside || (kind === "color" && !inside.startsWith("srgb "))) return;
  const numbers = inside.match(/-?[\d.]+(?:e-?\d+)?/g)?.map(Number) ?? [];
  const [red, green, blue, alpha = 1] = kind === "color" ? numbers : numbers.map((n, i) => (i < 3 ? n / 255 : n));
  if (red === undefined || green === undefined || blue === undefined) return;
  const within = (n: number) => Math.max(0, Math.min(1, n));
  return [within(red), within(green), within(blue), within(alpha)];
}

/** `#rrggbb`, with the opacity only when it is one that can be seen through. */
export function toHex(color: string): string | undefined {
  const parsed = parse(color);
  if (!parsed) return;
  const two = (n: number) => Math.round(n * 255).toString(16).padStart(2, "0");
  const hex = parsed.map(two).join("");
  return `#${hex.endsWith("ff") ? hex.slice(0, 6) : hex}`;
}

const over = ([r, g, b, a]: Rgba, [r2, g2, b2]: Rgba): Rgba => [r * a + r2 * (1 - a), g * a + g2 * (1 - a), b * a + b2 * (1 - a), 1];

function brightness([red, green, blue]: Rgba): number {
  const [r, g, b] = [red, green, blue].map((n) => (n <= 0.04045 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4)) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** 1 to 21. What can be seen through stands on `ground`. */
export function contrast(text: string, back: string, ground = "#000000"): number {
  const [front, behind, under] = [parse(text), parse(back), parse(ground)];
  if (!front || !behind || !under) return 21;
  const plate = over(behind, over(under, [0, 0, 0, 1]));
  const [one, other] = [brightness(over(front, plate)), brightness(plate)];
  return (Math.max(one, other) + 0.05) / (Math.min(one, other) + 0.05);
}

/** What the colours of filled buttons are where nothing sets them. */
const follows: Record<string, string> = { solid: "accent", solidText: "accentFg" };

/** The theme's own colour, or the one it starts from. */
function colorOf(theme: CustomTheme, id: string): string {
  const color = valueOf(theme, `colors.${id}`) ?? startOf(theme).get(id);
  if (color === undefined && follows[id]) return colorOf(theme, follows[id]);
  return String(color ?? tokens.find((token) => token.id === id)?.default ?? "");
}

const pairs = [
  ["text", "bg"],
  ["text", "surface"],
  ["text", "surface2"],
  ["muted", "bg"],
  ["muted", "surface"],
  ["accentFg", "accent"],
  ["solidText", "solid"],
] as const;

/** Texts that are hard to read, where the theme sets one of the two colours. */
export function hardToRead(theme: CustomTheme): { text: string; back: string; ratio: number }[] {
  const isOwn = (id: string) => valueOf(theme, `colors.${id}`) !== undefined;
  const ground = colorOf(theme, "bg");
  return pairs
    .filter(([text, back]) => isOwn(text) || isOwn(back))
    .map(([text, back]) => ({ text, back, ratio: contrast(colorOf(theme, text), colorOf(theme, back), ground) }))
    .filter(({ ratio }) => ratio < READABLE);
}
