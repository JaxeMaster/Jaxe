// The texts, from src/locales/*.json. English is complete; the other languages fall back to it. src/translations has
// translations of what the PowerShell launcher has in English only, and of this launcher's own texts.
import english from "../locales/en.json" with { type: "json" };
import { strings } from "../strings/index.ts";
import { rows, schema } from "./schema.ts";
import { withoutStar } from "./values.ts";

type Texts = Record<string, string>;

const files: Record<string, () => Promise<{ default: Texts }>> = {
  es: () => import("../locales/es.json", { with: { type: "json" } }),
  pt: () => import("../locales/pt.json", { with: { type: "json" } }),
  fr: () => import("../locales/fr.json", { with: { type: "json" } }),
  ru: () => import("../locales/ru.json", { with: { type: "json" } }),
  de: () => import("../locales/de.json", { with: { type: "json" } }),
  tr: () => import("../locales/tr.json", { with: { type: "json" } }),
  zhs: () => import("../locales/zhs.json", { with: { type: "json" } }),
  zht: () => import("../locales/zht.json", { with: { type: "json" } }),
  ko: () => import("../locales/ko.json", { with: { type: "json" } }),
  ja: () => import("../locales/ja.json", { with: { type: "json" } }),
};
const translations: typeof files = {
  es: () => import("../translations/es.json", { with: { type: "json" } }),
  fr: () => import("../translations/fr.json", { with: { type: "json" } }),
  ja: () => import("../translations/ja.json", { with: { type: "json" } }),
  ko: () => import("../translations/ko.json", { with: { type: "json" } }),
  pt: () => import("../translations/pt.json", { with: { type: "json" } }),
  ru: () => import("../translations/ru.json", { with: { type: "json" } }),
  tr: () => import("../translations/tr.json", { with: { type: "json" } }),
  zhs: () => import("../translations/zhs.json", { with: { type: "json" } }),
  zht: () => import("../translations/zht.json", { with: { type: "json" } }),
  de: () => import("../translations/de.json", { with: { type: "json" } }),
};

// PowerShell looks texts up without regard to case, and the languages rely on it (opt.Off also names "off").
const table = (texts: Texts) => new Map(Object.entries(texts).map(([key, text]) => [key.toLowerCase(), text]));

const fallback = table({ ...english, ...strings });
let current = new Map<string, string>();
let code = "en";

export const languageCode = () => code;
/** For the page's lang attribute and for upper case. */
export const languageTag = () => ({ zhs: "zh-Hans", zht: "zh-Hant" })[code] ?? code;

/** Switches to a language by the name jaxe.ini has for it. An unknown name is English. */
export async function setLanguage(name: string): Promise<void> {
  const next = schema.languages.find((l) => l.name.toLowerCase() === name.toLowerCase())?.code ?? "en";
  const [own, texts] = await Promise.all([translations, files].map(async (all) => (await all[next]?.())?.default));
  current = table({ ...own, ...texts });
  code = next;
}

const adjusted = new Map<string, (text: string) => string>();

/** Changes a text wherever it shows: one that names something the player can change elsewhere, such as a mod's key. */
export const adjust = (key: string, change: (text: string) => string): void => void adjusted.set(key.toLowerCase(), change);

function find(key: string): string | undefined {
  const own = key.toLowerCase();
  const text = current.get(own) ?? fallback.get(own);
  return text === undefined ? undefined : (adjusted.get(own)?.(text) ?? text);
}

export const has = (key: string) => find(key) !== undefined;

/**
 * The text for a key with {0}, {1}, ... filled in. An unknown key shows as itself. Some texts of the PowerShell launcher
 * have a format in a place, {0:F1}. The values already have it.
 */
export function t(key: string, ...values: (string | number)[]): string {
  const text = find(key) ?? key;
  return values.length ? text.replace(/\{(\d+)(?::[^}]*)?\}/g, (all, n) => String(values[Number(n)] ?? all)) : text;
}

/** A text the backend names: its key and what goes into it, which can be texts again. */
export interface Text {
  key: string;
  args: (string | Text)[];
}

export const say = ({ key, args }: Text): string => t(key, ...args.map((arg) => (typeof arg === "string" ? arg : say(arg))));

export const upper = (text: string) => text.toLocaleUpperCase(languageTag());

/** A choice as a control shows it: Get-OptDisplay and Get-SliderText. The values themselves are English. */
export function choiceText(key: string, value: string): string {
  if (key === "Extra") return value || t("ui.empty");
  if (key === "Theme" || key === "Language") return value;
  if (key === "FlickerProtection") return t(`shadow.${value}`);
  if (key === "AmdNrQuickNr" && value === "On") return "AMD-NR";
  if (rows.get(key)?.row.kind === "slider" && value !== "Default") return sliderText(key, value);
  if (code === "en") return value;
  const plain = withoutStar(value);
  const text = find(`opt.${plain}`) ?? plain;
  return plain === value ? text : `★ ${text}`;
}

/** Get-SliderText: the values are the engine's own numbers. */
function sliderText(key: string, value: string): string {
  if (key === "CameraFov") return `${value}×`;
  if (value === "Profile") return key === "D_lens_flare_intensity" ? "100%" : t("opt.Profile");
  if (value === "off") return t("ui.sliderOff");
  const number = Number(value);
  if (!value || Number.isNaN(number)) return value;
  if (key === "D_exposure") return `${number > 0 ? "+" : ""}${number.toFixed(2)} EV`;
  return `${Math.round(number * 100)}%`;
}

/** The line under a setting's name: the first sentence of its help. */
export function hint(key: string): string {
  const line = (find(`help.${key}`) ?? "").split("\n")[0]!.trim();
  // Not a point inside brackets: "(e.g. 120 Hz)".
  const sentence = /^((?:\([^)]*\)|[^(])+?[.!?])(\s|$)/.exec(line)?.[1];
  return sentence && sentence.length >= 16 ? sentence : line;
}

export const helpParagraphs = (key: string) =>
  (find(`help.${key}`) ?? "")
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
