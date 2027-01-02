// What a theme can set, and which values fit. schema/theme.json is the list; the Rust side checks files against it too.
import catalogue from "../../schema/theme.json" with { type: "json" };

export interface Token {
  /** Unique over all groups. */
  id: string;
  type: "color" | "number" | "choice" | "font" | "gradient" | "image";
  /** The CSS variable it sets on :root, or the attribute it sets on <html>. An image has neither: see theme.ts. */
  var?: string;
  attr?: string;
  /** Of a number. */
  unit?: "px" | "%" | "ms";
  min?: number;
  max?: number;
  step?: number;
  /** Of a choice. */
  choices?: readonly string[];
  default?: string | number;
  /** The CSS value it has instead of a default: it follows other colours. */
  derived?: string;
}

export interface Group {
  id: string;
  tokens: readonly Token[];
}

export const groups = catalogue.groups as readonly Group[];
export const tokens: readonly Token[] = groups.flatMap((group) => group.tokens);

export const LONGEST_FONT = 200;
export const LONGEST_GRADIENT = 2000;
export const LARGEST_IMAGE = 8 * 1024 * 1024;

const COLOR = /^#(?:[0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const IMAGE = /^data:image\/(?:png|jpeg|webp|gif);base64,[A-Za-z0-9+/]+={0,2}$/;
const GENERIC = new Set(["serif", "sans-serif", "monospace", "cursive", "fantasy", "system-ui", "ui-serif", "ui-sans-serif", "ui-monospace", "ui-rounded"]);
const GRADIENTS = /^(?:repeating-)?(?:linear|radial|conic)-gradient$/;
const COLOR_FUNCTIONS = /^(?:rgba?|hsla?|color-mix)$/;

/** Every family in quotes, so that no name can break the list, with the default ones for where none is installed. */
function families(text: string, others: string): string | undefined {
  if (text.length > LONGEST_FONT || !/^[\p{Alphabetic}\p{N} ,"'-]+$/u.test(text)) return;
  const names = text.split(",").map((name) => name.replace(/["']/g, "").trim());
  if (names.some((name) => !name)) return;
  return [...names.map((name) => (GENERIC.has(name.toLowerCase()) ? name : `"${name}"`)), others].join(", ");
}

/** One or more gradients with commas between them, and nothing in them that could load something. */
function gradients(text: string): string | undefined {
  if (text.length > LONGEST_GRADIENT || !/^[a-z0-9#%.,()\s/+-]+$/i.test(text)) return;
  let depth = 0;
  let outside = "";
  for (const [part] of text.matchAll(/[a-z-]*\(|\)|[^()]/gi)) {
    if (part.endsWith("(")) {
      const name = part.slice(0, -1).toLowerCase();
      if (!(depth ? COLOR_FUNCTIONS : GRADIENTS).test(name)) return;
      if (!depth) outside += "g";
      depth++;
    } else if (part === ")") {
      if (--depth < 0) return;
    } else if (!depth && part.trim()) outside += part;
  }
  return !depth && /^g(?:,g)*$/.test(outside) ? text : undefined;
}

/** The last image. The editor asks again on every step of a slider, and an image can have eleven million characters. */
let last = { text: "", css: undefined as string | undefined };

function image(text: string): string | undefined {
  if (text !== last.text) {
    const bytes = (text.length - text.indexOf(",") - 1) * 0.75;
    last = { text, css: bytes <= LARGEST_IMAGE + 2 && IMAGE.test(text) ? `url("${text}")` : undefined };
  }
  return last.css;
}

/** A theme's value as CSS, or as the attribute's value. Undefined when it does not fit the token. */
export function cssValue(token: Token, value: unknown): string | undefined {
  if (token.type === "number") {
    const fits = typeof value === "number" && value >= token.min! && value <= token.max!;
    return fits ? `${value}${token.unit ?? ""}` : undefined;
  }
  if (typeof value !== "string") return;
  switch (token.type) {
    case "color":
      return COLOR.test(value) ? value : undefined;
    case "choice":
      return token.choices!.includes(value) ? value : undefined;
    case "font":
      return families(value, String(token.default));
    case "gradient":
      return gradients(value);
    case "image":
      return image(value);
  }
}
