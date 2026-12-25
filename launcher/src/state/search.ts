// Search over every setting, tool and fix. A hit has every typed word somewhere: in its name, its key in jaxe.ini, the
// switches it sets, its other names, its choices, its help or its section. The best hit comes first. Accents and
// punctuation do not matter, and when nothing matches, one typo is forgiven.
// `normalize` and `near` come from the vicity launcher's search.ts (GPL-3.0-or-later), and so does the way of ranking:
// points for each word by where it was found, more for a whole word, and most for a query that is the name, the key
// or another name as a whole. New here: where in a word a hit may begin, and how short words are treated.

export interface Entry {
  id: string;
  name: string;
  /** The help and the section. */
  text: string;
  /** What it is called in files: its key in jaxe.ini and the engine's switches it sets. */
  keys?: readonly string[];
  /** Other names players have for it. A query that is one of them as a whole finds it first. */
  alias?: readonly string[];
  /** The labels of its choices. A query that is one of them as a whole finds it before a mention of the word. */
  choices?: readonly string[];
  /** Something to look up, not to change: it comes after a setting or a tool that is about as good a hit. */
  minor?: boolean;
}

export function normalize(text: string): string {
  return text
    .toLowerCase()
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim();
}

// One letter wrong, missing, added or swapped. Only in longer words without digits: a typo in a short one (FG, RT)
// would match half of the settings.
export function near(word: string, token: string): boolean {
  if (word.length < 5 || Math.abs(word.length - token.length) > 1 || /\d/.test(word + token)) return false;
  let i = 0;
  while (i < word.length && word[i] === token[i]) i++;
  if (word.length !== token.length) {
    return word.length > token.length ? word.slice(i + 1) === token.slice(i) : word.slice(i) === token.slice(i + 1);
  }
  return (
    word.slice(i + 1) === token.slice(i + 1) ||
    (word[i] === token[i + 1] && word[i + 1] === token[i] && word.slice(i + 2) === token.slice(i + 2))
  );
}

/** How a typed word lies in a text: not at all, inside one of its words, at the start of one, or as whole words. */
const Fit = { None: 0, Inside: 1, Start: 2, Whole: 3 } as const;
type Fit = (typeof Fit)[keyof typeof Fit];

/** The words of a text without the spaces, and where each of them begins or ends: "vsync" finds "V-Sync". */
interface Field {
  compact: string;
  edges: Uint8Array;
}

function field(words: readonly string[]): Field {
  const edges = new Uint8Array(words.reduce((sum, word) => sum + word.length, 0) + 1);
  let at = 0;
  for (const word of words) {
    edges[at] = 1;
    at += word.length;
  }
  edges[at] = 1;
  return { compact: words.join(""), edges };
}

/** `joins`: the word may begin with the end of one word and go on in the next, as "vsync" does in "V-Sync". */
function fit({ compact, edges }: Field, word: string, joins: boolean): Fit {
  let best: Fit = Fit.None;
  for (let at = compact.indexOf(word); at >= 0; at = compact.indexOf(word, at + 1)) {
    const end = at + word.length;
    if (edges[at] && edges[end]) return Fit.Whole;
    if (best === Fit.Start || (best === Fit.Inside && !edges[at])) continue;
    let within = true;
    for (let i = at + 1; i < end && within; i++) within = !edges[i];
    if (edges[at] ? within || joins : within) best = edges[at] ? Fit.Start : Fit.Inside;
  }
  return best;
}

// The fields, the best first, with the points of a word by its fit. A name beats a key, a key another name, that a
// choice, and all of them the help.
const POINTS: readonly (readonly number[])[] = [
  [0, 30, 70, 100],
  [0, 25, 60, 90],
  [0, 15, 45, 80],
  [0, 10, 30, 50],
  [0, 5, 12, 20],
];
const [NAME, KEYS, ALIAS] = [0, 1, 2];
/** For a word the name begins with. */
const FIRST = 15;
/** For a word that is only nearly there. */
const TYPO = 20;
/** What a minor entry is behind: more than a whole word is ahead of the start of one. */
const MINOR = 40;
/** For a query that is the whole name, a whole key, another name or a choice, or with which the name or an abbreviation begins, or that is words of the name. */
const [IS_NAME, IS_KEY, IS_ALIAS, IS_CHOICE, BEGINS_NAME, BEGINS_ALIAS, IN_NAME] = [1000, 900, 500, 400, 150, 100, 60];

// Scripts that write no spaces: a word of two signs is a whole word there and stands anywhere in a run of them.
const unspaced = /[\p{sc=Han}\p{sc=Hiragana}\p{sc=Katakana}\p{sc=Hangul}]/u;

/**
 * The least fit a word needs in each field. Short words (RT, AF, FG, LOD) are parts of far too many others: up to two
 * letters have to begin a word, and be a whole one in a choice or the help; three have to begin one.
 */
function least(word: string): readonly Fit[] {
  if (word.length > 3 || unspaced.test(word)) return POINTS.map(() => Fit.Inside);
  return POINTS.map((_, at) => (word.length < 3 && at > ALIAS ? Fit.Whole : Fit.Start));
}

const words = (text: string): string[] => normalize(text).split(" ").filter(Boolean);
/** A key has words too: `PauseFps`, `D_lod_scale`. */
const keyWords = (key: string): string[] => words(key.replace(/(\p{Ll}|\p{N})(\p{Lu})/gu, "$1 $2"));
const joined = (text: string): string => normalize(text).replaceAll(" ", "");

/** Finds the ids of the entries that match, the best first. Equal ones stay in the order of `entries`. */
export function searcher(entries: readonly Entry[]): (query: string) => string[] {
  const index = entries.map(({ id, name, text, keys = [], alias = [], choices = [], minor = false }, order) => {
    const lists = [words(name), keys.flatMap(keyWords), alias.flatMap(words), choices.flatMap(words), words(text)];
    const fields = lists.map(field);
    return {
      id,
      order,
      minor,
      fields,
      // Everything at once, to pass over the many entries that do not have a word at all.
      all: fields.map(({ compact }) => compact).join("\n"),
      name: joined(name),
      keys: new Set(keys.map(joined)),
      alias: [...new Set(alias.map(joined))],
      // The abbreviations among them: one word.
      short: alias.filter((other) => words(other).length === 1).map(joined),
      choices: new Set(choices.map(joined)),
      tokens: [...new Set(lists.slice(NAME, ALIAS + 1).flat())],
    };
  });
  type Indexed = (typeof index)[number];

  /** The points of one word, 0 when it is nowhere. */
  const points = ({ all, fields }: Indexed, word: string, needs: readonly Fit[]): number => {
    if (!all.includes(word)) return 0;
    let best = 0;
    for (let at = 0; at < fields.length; at++) {
      const own = POINTS[at]!;
      if (own[Fit.Whole]! <= best) break;
      // Only a name and a key are typed in one piece. In the help, "in play" is not the start of "input".
      const found = fit(fields[at]!, word, at <= KEYS);
      if (found === Fit.None || found < needs[at]!) continue;
      const first = at === NAME && found !== Fit.Inside && fields[NAME]!.compact.startsWith(word) ? FIRST : 0;
      best = Math.max(best, own[found]! + first);
    }
    return best;
  };

  const whole = (entry: Indexed, query: string): number => {
    if (entry.name === query) return IS_NAME;
    if (entry.keys.has(query)) return IS_KEY;
    if (entry.alias.includes(query)) return IS_ALIAS;
    if (entry.choices.has(query)) return IS_CHOICE;
    if (query.length < 2 || entry.minor) return 0;
    const { compact, edges } = entry.fields[NAME]!;
    if (compact.startsWith(query)) return BEGINS_NAME;
    if (entry.short.some((other) => other.startsWith(query))) return BEGINS_ALIAS;
    for (let at = compact.indexOf(query, 1); at > 0; at = compact.indexOf(query, at + 1)) if (edges[at]) return IN_NAME;
    return 0;
  };

  return (query) => {
    const typed = normalize(query)
      .split(" ")
      .filter(Boolean)
      .map((word) => ({ word, needs: least(word) }));
    if (!typed.length) return [];
    const all = typed.map(({ word }) => word).join("");
    const rank = (typo: boolean) => {
      const hits: { entry: Indexed; score: number }[] = [];
      for (const entry of index) {
        let score = 0;
        for (const { word, needs } of typed) {
          const own = points(entry, word, needs) || (typo && entry.tokens.some((token) => near(word, token)) ? TYPO : 0);
          if (!own) {
            score = 0;
            break;
          }
          score += own;
        }
        if (score) hits.push({ entry, score: score + whole(entry, all) - (entry.minor ? MINOR : 0) });
      }
      return hits;
    };
    let hits = rank(false);
    if (!hits.length) hits = rank(true);
    return hits.sort((a, b) => b.score - a.score || a.entry.order - b.entry.order).map(({ entry }) => entry.id);
  };
}
