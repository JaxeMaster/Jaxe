import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { afterEach, test } from "node:test";
import { choiceText, has, hint, helpParagraphs, languageTag, setLanguage, t, upper } from "../src/state/i18n.ts";
import { rows, schema } from "../src/state/schema.ts";
import { strings } from "../src/strings/index.ts";
import { rustSources, sources } from "./sources.mjs";

const folder = new URL("../src/locales/", import.meta.url);
const locales = Object.fromEntries(readdirSync(folder).map((name) => [name.replace(".json", ""), JSON.parse(readFileSync(new URL(name, folder), "utf8"))]));
const { en: english, ...others } = locales;
const ownFolder = new URL("../src/translations/", import.meta.url);
const translations = Object.fromEntries(readdirSync(ownFolder).filter((name) => name.endsWith(".json")).map((name) => [
  name.slice(0, -5), JSON.parse(readFileSync(new URL(name, ownFolder), "utf8"))
]));
const lower = (texts) => new Set(Object.keys(texts).map((key) => key.toLowerCase()));

afterEach(() => setLanguage("English"));

test("there is a file for every language of the launcher", () => {
  assert.deepEqual(Object.keys(locales).sort(), schema.languages.map(({ code }) => code).sort());
});

test("own texts do not hide texts of the PowerShell launcher", () => {
  const keys = lower(english);
  assert.deepEqual(Object.keys(strings).filter((key) => keys.has(key.toLowerCase())), []);
});

test("every text the window and the backend ask for exists, and every own text is asked for", () => {
  const rust = rustSources().map((file) => file.replace(/#\[cfg\(test\)\]\s*(?:pub )?mod tests \{[^]*$/, ""));
  const code = [...sources(), ...rust].join("\n");
  const asked = [...code.matchAll(/\b(?:t\(|text!\()\s*"([^"]+)"/g)].map((m) => m[1]);
  assert.ok(asked.length > 40);
  assert.deepEqual(asked.filter((key) => !has(key)), []);
  // Keys put together at run time. theme.test.mjs looks at those of the themes, controls.test.mjs at those of the keys, mods-page.test.mjs at the mods to find.
  const built = /^(app\.(none|missing|unreadable)|sec\..+|themes\.(group|token|choice)\..+|controls\.(act|key|reserved)\..+|discover\..+)$/;
  assert.deepEqual(Object.keys(strings).filter((key) => !built.test(key) && !code.includes(`"${key}"`)), []);
});

test("an own text belongs to one file", () => {
  const dir = new URL("../src/strings/", import.meta.url);
  const keys = readdirSync(dir).filter((name) => name.endsWith(".json")).flatMap((name) => Object.keys(JSON.parse(readFileSync(new URL(name, dir), "utf8"))));
  assert.deepEqual(keys.filter((key, i) => keys.indexOf(key) !== i), []);
});

test("pages, sections, settings, tools and fixes all have their texts", () => {
  const keys = [
    ...schema.pages.flatMap((page) => [`nav.${page.key}`, `page.${page.key}.title`, `page.${page.key}.sub`, ...page.sections.map((s) => `sec.${s.title}`)]),
    ...[...rows.keys()].flatMap((key) => [`lbl.${key}`, `help.${key}`]),
    ...schema.tools.flatMap(({ name, group }) => [`tool.${name}`, `tooldesc.${name}`, `sec.${group}`]),
    ...schema.fixes.flatMap(({ key }) => [`fix.${key}.title`, `fix.${key}.desc`]),
  ];
  assert.deepEqual(keys.filter((key) => !has(key)), []);
});

test("translations keep the placeholders of the English text", () => {
  const slots = (text) => [...new Set(text.match(/\{\d+\}/g) ?? [])].sort().join();
  const byKey = new Map(Object.entries({ ...english, ...strings }).map(([key, text]) => [key.toLowerCase(), text]));
  const wrong = [...Object.entries(others), ...Object.entries(translations)].flatMap(([code, texts]) =>
    Object.entries(texts)
      .filter(([key, text]) => byKey.has(key.toLowerCase()) && slots(byKey.get(key.toLowerCase())) !== slots(text))
      .map(([key]) => `${code}: ${key}`),
  );
  assert.deepEqual(wrong, []);
});

test("German is complete, and its own file has only what jaxe.ps1 has not translated, line for line", () => {
  const all = { ...english, ...strings };
  const [theirs, own] = [lower(others.de), lower(translations.de)];
  assert.deepEqual(Object.keys(all).filter((key) => !theirs.has(key.toLowerCase()) && !own.has(key.toLowerCase())), [], "without German");
  assert.deepEqual(Object.keys(translations.de).filter((key) => !(key in all)), [], "without English");
  assert.deepEqual(Object.keys(translations.de).filter((key) => theirs.has(key.toLowerCase())), [], "now in lang-de.ps1: remove them here");
  const lines = (text) => text.split("\n").length;
  assert.deepEqual(Object.keys(translations.de).filter((key) => lines(translations.de[key]) !== lines(all[key])), []);
});

test("a language translates what it has and leaves the rest in English", async () => {
  for (const { name, code } of schema.languages) {
    await setLanguage(name);
    if (code === "en") continue;
    assert.equal(t("nav.Graphics"), others[code]["nav.Graphics"], name);
    const own = translations[code] ?? {};
    assert.equal(t("app.preview"), own["app.preview"] ?? "Preview", name);
    const missing = Object.keys(english).find((key) => !lower({ ...others[code], ...own }).has(key.toLowerCase()));
    if (missing) assert.equal(t(missing), english[missing], name);
  }
  await setLanguage("Klingon");
  assert.equal(t("nav.Graphics"), english["nav.Graphics"]);
});

test("texts are found whatever the case of the key, and filled in", async () => {
  assert.equal(t("NAV.graphics"), t("nav.Graphics"));
  assert.equal(t("app.outside", "V-Sync"), "Changed outside this window: V-Sync");
  assert.equal(t("no.such.text"), "no.such.text");
  await setLanguage("Türkçe");
  assert.equal(languageTag(), "tr");
  assert.equal(upper("sistem"), "SİSTEM");
});

test("choices read as in the PowerShell launcher", async () => {
  assert.equal(choiceText("CameraFov", "1.1"), "1.1×");
  assert.equal(choiceText("CameraFov", "Default"), "Default");
  assert.equal(choiceText("Extra", ""), t("ui.empty"));
  await setLanguage("Türkçe");
  assert.equal(choiceText("Overlay", "Off"), others.tr[Object.keys(others.tr).find((key) => key.toLowerCase() === "opt.off")]);
  assert.equal(choiceText("Theme", "Red"), "Red");
});

test("the hint is the first sentence of the help, unless that is only a word or two", () => {
  for (const key of rows.keys()) {
    const [first] = helpParagraphs(key);
    assert.ok(first.startsWith(hint(key)) && hint(key).length > 0, key);
  }
  assert.equal(hint("Window"), "Fullscreen uses Borderless.");
});

test("a hint does not end inside brackets, in any language", async () => {
  for (const { name } of schema.languages) {
    await setLanguage(name);
    const open = [...rows.keys()].filter((key) => hint(key).split("(").length !== hint(key).split(")").length);
    assert.deepEqual(open, [], name);
  }
  await setLanguage("Deutsch");
  assert.equal(hint("AmdNrMfgTargetFps"), "Ziel-Bildrate des Monitors für Dynamisches MFG (z. B. 120, 144, 165 oder 240 Hz).");
  assert.equal(hint("Console"), "Das Profil verwendet Series X.");
});
