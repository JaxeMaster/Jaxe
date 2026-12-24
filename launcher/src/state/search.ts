// Search over every setting, tool and fix. A hit has every typed word somewhere in its name, help or section, as in the
// PowerShell launcher. New here: accents and punctuation do not matter, and when nothing matches, one typo is forgiven.
// `normalize` and `near` come from the vicity launcher's search.ts (GPL-3.0-or-later).

export interface Entry {
  id: string;
  name: string;
  text: string;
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

/** Finds the ids of the entries that match, in the order of `entries`. */
export function searcher(entries: readonly Entry[]): (query: string) => string[] {
  const index = entries.map(({ id, name, text }) => {
    const all = normalize(`${name} ${text}`);
    return { id, all, compact: all.replaceAll(" ", ""), names: normalize(name).split(" ") };
  });
  return (query) => {
    const words = normalize(query).split(" ").filter(Boolean);
    if (!words.length) return [];
    const has = (entry: (typeof index)[number], word: string) => entry.all.includes(word) || entry.compact.includes(word);
    const exact = index.filter((entry) => words.every((word) => has(entry, word)));
    const hits = exact.length
      ? exact
      : index.filter((entry) => words.every((word) => has(entry, word) || entry.names.some((token) => near(word, token))));
    return hits.map((entry) => entry.id);
  };
}
