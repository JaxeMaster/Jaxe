// What a pressed key is called in bindings.ini, and what the player reads for it. No DOM.
import { has, t } from "../../state/i18n.ts";

/** Windows' numbers of the keys that have a name: NAMED in src-tauri/src/controls/keys.rs. */
const named: Readonly<Record<number, string>> = {
  8: "Backspace",
  9: "Tab",
  13: "Enter",
  16: "Shift",
  17: "Ctrl",
  18: "Alt",
  20: "CapsLock",
  27: "Esc",
  32: "Space",
  33: "PageUp",
  34: "PageDown",
  35: "End",
  36: "Home",
  37: "Left",
  38: "Up",
  39: "Right",
  40: "Down",
  45: "Insert",
  46: "Delete",
};

/** The browser's numbers of the mouse buttons. */
const buttons = ["Mouse1", "Mouse3", "Mouse2", "Mouse4", "Mouse5"];

export const mouseKey = (button: number): string | undefined => buttons[button];
export const wheelKey = (deltaY: number): string | undefined => (deltaY ? (deltaY < 0 ? "WheelUp" : "WheelDown") : undefined);

/** Undefined for what is no key of its own, such as a letter an input method is still making. */
export function keyOf({ code, keyCode }: Pick<KeyboardEvent, "code" | "keyCode">): string | undefined {
  // Both positions give the engine M on AZERTY. Use F10's exact positions only for this pair.
  if (code === "KeyM" && keyCode === 0xbc) return "M:32";
  if (code === "Semicolon" && keyCode === 0x4d) return "M:27";
  // Letters are places on a US keyboard to the game: Z is the key left of X, whatever is printed on it.
  const [, plain] = /^(?:Key([A-Z])|Digit(\d))$/.exec(code)?.filter(Boolean) ?? [];
  if (plain) return plain;
  // Windows' own number for all others, as the game sees them. 91 and 92 are the Windows keys, 229 is an input method.
  if (!code || keyCode < 1 || keyCode > 254 || [91, 92, 229].includes(keyCode)) return;
  if (keyCode in named) return named[keyCode];
  // A letter on another place, such as the French M.
  if ((keyCode >= 48 && keyCode <= 57) || (keyCode >= 65 && keyCode <= 90)) return String.fromCharCode(keyCode);
  if (keyCode >= 96 && keyCode <= 105) return `Num${keyCode - 96}`;
  if (keyCode >= 112 && keyCode <= 123) return `F${keyCode - 111}`;
  return `0x${keyCode.toString(16).toUpperCase().padStart(2, "0")}`;
}

/** What is printed on the letters of the player's keyboard, by their places. Empty where nobody says. */
let printed: Readonly<Record<string, string>> = {};
interface Layouts {
  getLayoutMap?(): Promise<ReadonlyMap<string, string>>;
}

/** Asks for the letters. Whether they changed. */
export async function readLetters(keyboard = (navigator as { keyboard?: Layouts }).keyboard): Promise<boolean> {
  const map = await keyboard?.getLayoutMap?.().catch(() => undefined);
  const places = [...(map ?? [])].filter(([, text]) => /^\S$/u.test(text)).map(([code, text]) => [/^Key([A-Z])$/.exec(code)?.[1], text.toLocaleUpperCase()] as const);
  // The game takes two keys for the letter of a key that is on no letter's place: the French M, and what is on the place of M.
  const beside = new Set(places.flatMap(([place, text]) => (place ? [] : [text])));
  const shown = (place: string, text: string) => (text === place || !beside.has(place) ? text : /\p{L}/u.test(text) ? `${text} / ${place}` : place);
  const texts = places.flatMap(([place, text]) => (place ? [[place, shown(place, text)] as const] : []));
  // Two places can have the same capital: the Greek W and S are both a sigma.
  const isTwice = (text: string) => texts.filter(([, other]) => other === text).length > 1;
  const next = Object.fromEntries(texts.map(([place, text]) => [place, isTwice(text) ? `${text} / ${place}` : text]));
  for (const [code, text] of map ?? []) {
    if ((code === "KeyM" || code === "Semicolon") && text.trim()) next[code === "KeyM" ? ":32" : ":27"] = text.toLocaleUpperCase();
  }
  const changed = JSON.stringify(next) !== JSON.stringify(printed);
  printed = next;
  return changed;
}

const keypad: Readonly<Record<string, string>> = { "0x6A": "*", "0x6B": "+", "0x6D": "-", "0x6E": ".", "0x6F": "/" };

/** A key as the player knows it. `own`: what the backend found printed on keys without a name. */
export function keyText(key: string, own: Readonly<Record<string, string>> = {}): string {
  const at = key.indexOf(":");
  if (at >= 0) return printed[key.slice(at)] ?? own[key] ?? key;
  const digit = /^Num(\d)$/.exec(key)?.[1] ?? keypad[key];
  if (digit) return t("controls.key.Num", digit);
  if (has(`controls.key.${key}`)) return t(`controls.key.${key}`);
  if (/^[A-Z]$/.test(key)) return printed[key] ?? key;
  if (key.startsWith("0x")) return own[key] ?? t("controls.key.other", key);
  return key;
}

const range = (count: number, name: (i: number) => string) => Array.from({ length: count }, (_, i) => name(i));

/** Every key with a name, for picking one from a list. */
export const allKeys: readonly string[] = [
  ...buttons.toSorted(),
  "WheelUp",
  "WheelDown",
  ...range(26, (i) => String.fromCharCode(65 + i)),
  ...range(10, String),
  "Space",
  "Shift",
  "Ctrl",
  "Alt",
  "Tab",
  "Enter",
  "Esc",
  "Backspace",
  "CapsLock",
  "Up",
  "Down",
  "Left",
  "Right",
  "PageUp",
  "PageDown",
  "Home",
  "End",
  "Insert",
  "Delete",
  ...range(10, (i) => `Num${i}`),
  ...range(12, (i) => `F${i + 1}`),
];
