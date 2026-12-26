// The little Markdown that release notes use. They come from the internet, so this only finds out what a line is:
// notes.ts makes elements of a fixed kind from it, links are only their text, and HTML stays text. Every search has an
// end, so no text can keep the window busy.

/** A piece of a line. */
export interface Span {
  text: string;
  look?: "strong" | "em" | "code";
}

export type Block =
  | { kind: "title" | "heading" | "text"; text: Span[] }
  /** "1. Themes and colours": a numbered heading of the launcher's own list. */
  | { kind: "chapter"; mark: string; text: Span[] }
  | { kind: "item"; depth: number; mark?: string; text: Span[] }
  | { kind: "code"; text: string }
  | { kind: "table"; rows: Span[][][] };

const TOKEN =
  /\\([\\`*_{}[\]()#+\-.!<>|~])|`([^`]{1,500})`|!?\[([^[\]]{0,300})\]\((?:<[^<>]{0,1000}>|[^()\s<>]{0,1000})(?: {1,3}"[^"]{0,300}")?\)|\*\*|__|\*|_/g;
const MOST_COLUMNS = 12;

const isWord = (char: string | undefined) => char !== undefined && /[\p{L}\p{N}_]/u.test(char);
const isSpace = (char: string | undefined) => char === undefined || /\s/.test(char);

export function spans(line: string): Span[] {
  const found: Span[] = [];
  /** Where the text after each marker that has no end yet begins. */
  const open = new Map<string, number>();
  let at = 0;
  const add = (text: string, look?: Span["look"]) => {
    if (text) found.push(look ? { text, look } : { text });
  };
  for (const match of line.matchAll(TOKEN)) {
    const [all, escaped, code, label] = match;
    const end = match.index + all.length;
    add(line.slice(at, match.index));
    at = end;
    if (escaped !== undefined) add(escaped);
    else if (code !== undefined) add(code, "code");
    else if (label !== undefined) found.push(...spans(label));
    else {
      const [before, after] = [line[match.index - 1], line[end]];
      const start = open.get(all);
      // An underscore in a word, as in JAXE_THEME, is part of it.
      const inWord = all[0] === "_" && isWord(before) && isWord(after);
      if (start !== undefined && start < found.length && !isSpace(before) && !inWord) {
        const look = all.length === 2 ? "strong" : "em";
        for (let i = start; i < found.length; i++) if (!found[i]!.look) found[i] = { text: found[i]!.text, look };
        found[start - 1]!.text = "";
        // Markers opened in between are plain text.
        for (const [other, where] of open) if (where >= start) open.delete(other);
      } else {
        found.push({ text: all });
        if (start === undefined && !isSpace(after) && !inWord) open.set(all, found.length);
      }
    }
  }
  add(line.slice(at));
  return joined(found);
}

/** Neighbours that look the same become one. */
function joined(parts: readonly Span[]): Span[] {
  const result: Span[] = [];
  for (const part of parts) {
    const last = result.at(-1);
    if (!part.text) continue;
    if (last && last.look === part.look && part.look !== "code") last.text += part.text;
    else result.push({ ...part });
  }
  return result;
}

function withoutComments(text: string): string {
  const parts: string[] = [];
  let at = 0;
  for (;;) {
    const start = text.indexOf("<!--", at);
    const end = start < 0 ? -1 : text.indexOf("-->", start);
    if (end < 0) return parts.join("") + text.slice(at);
    parts.push(text.slice(at, start));
    at = end + 3;
  }
}

const cells = (line: string): Span[][] =>
  line
    .replace(/^\|/, "")
    .replace(/\|$/, "")
    .split("|", MOST_COLUMNS)
    .map((cell) => spans(cell.trim()));

/**
 * Reads notes line by line; as in the PowerShell launcher, each line is a paragraph. `own`: the launcher's own list,
 * with a title in capitals and numbered chapters.
 */
export function blocks(text: string, own = false): Block[] {
  const found: Block[] = [];
  let code: string[] | undefined;
  const endCode = () => {
    if (code?.length) found.push({ kind: "code", text: code.join("\n") });
    code = undefined;
  };
  for (const raw of withoutComments(text).split(/\r?\n/)) {
    const line = raw.trim();
    if (/^(?:```|~~~)/.test(line)) {
      if (code) endCode();
      else code = [];
      continue;
    }
    if (code) {
      code.push(raw);
      continue;
    }
    // Also the line under a heading.
    if (!line || /^([-=_*])\1{2,}$/.test(line)) continue;
    const indent = raw.length - raw.trimStart().length;
    const depth = Math.min(3, Math.floor((indent + 1) / 3));
    const last = found.at(-1);
    let match: RegExpExecArray | null;
    if (own && !found.length && /^[^a-z]{6,}$/.test(line)) found.push({ kind: "title", text: spans(line) });
    else if ((match = /^#{1,6}\s+(.*)$/.exec(line))) found.push({ kind: "heading", text: spans(match[1]!) });
    else if ((match = /^[-*•+]\s+(.*)$/.exec(line))) found.push({ kind: "item", depth, text: spans(match[1]!) });
    else if ((match = /^(\d{1,4})[.)]\s+(.*)$/.exec(line))) {
      const [, mark, rest] = match as unknown as [string, string, string];
      if (own && !indent) found.push({ kind: "chapter", mark, text: spans(rest) });
      else found.push({ kind: "item", depth, mark: `${mark}.`, text: spans(rest) });
    } else if (line.startsWith("|") && line.length > 1) {
      if (/^[|:\s-]+$/.test(line)) continue;
      if (last?.kind === "table") last.rows.push(cells(line));
      else found.push({ kind: "table", rows: [cells(line)] });
    } else if (last?.kind === "item" && indent > 1) last.text.push({ text: " " }, ...spans(line));
    else found.push({ kind: "text", text: spans(line) });
  }
  endCode();
  for (const block of found) if (block.kind === "item") block.text = joined(block.text);
  return found;
}
