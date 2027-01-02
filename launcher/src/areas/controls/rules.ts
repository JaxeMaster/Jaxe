// Which key does what, by the game's own rules. No DOM.
import raw from "../../../schema/controls.json" with { type: "json" };
import { has, t } from "../../state/i18n.ts";
import { normalize } from "../../state/search.ts";

export const defaults: Readonly<Record<string, readonly string[]>> = Object.fromEntries(raw.controls as [string, string[]][]);
export const padButtons = raw.pad;
const contexts: Readonly<Record<string, number>> = raw.contexts;

export type Keys = Readonly<Record<string, readonly string[]>>;

/** More than these an action does not get: MOST_KEYS in the backend. */
export const MOST_KEYS = 6;

/** The actions in the order of the page. Those a later engine has are added to the second group. */
const order: readonly (readonly [group: string, actions: readonly string[]])[] = [
  ["move", ["MoveUp", "MoveDown", "MoveLeft", "MoveRight", "Camera", "RS"]],
  ["act", ["RT", "LT", "A", "B", "X", "Y", "LB", "RB", "LS", "Focus", "Handbrake", "OnFootHold"]],
  ["dpad", ["Menu", "View", "DpadUp", "DpadDown", "DpadLeft", "DpadRight"]],
  ["stick", ["RightStickMouse", "LookUp", "LookDown", "LookLeft", "LookRight"]],
  ["light", ["LightLT", "LTLess", "LTMore", "LightRT", "RTLess", "RTMore", "FullRT"]],
  ["air", Object.keys(defaults).filter((name) => name.startsWith("Aircraft"))],
];
const placed = new Set(order.flatMap(([, actions]) => actions));
export const groups = order.map(([group, actions]) => ({
  group,
  actions: [...actions.filter((name) => name in defaults), ...(group === "act" ? Object.keys(defaults).filter((name) => !placed.has(name)) : [])],
}));

export const actionName = (action: string) => t(`controls.act.${action}`);
export const actionAbout = (action: string) => (has(`controls.act.${action}.about`) ? t(`controls.act.${action}.about`) : "");

/** The action of the keys page that a button of the game is. */
const ofButton: Readonly<Record<string, string>> = { up: "DpadUp", down: "DpadDown", left: "DpadLeft", right: "DpadRight", view: "View", menu: "Menu" };
export const actionOf = (id: string) => ofButton[id] ?? id.toUpperCase();

const isMouse = (key: string) => key.startsWith("Mouse");
const isWheel = (key: string) => key.startsWith("Wheel");

/** What the game reads for an action: it takes the sticks from the keyboard only, and what is held never from the wheel. */
export function takes(action: string): "all" | "buttons" | "keys" {
  if (/^(Move|Look)|^Camera$/.test(action)) return "keys";
  return /^(Light|LTLess|LTMore|RTLess|RTMore|FullRT|RightStickMouse)/.test(action) ? "buttons" : "all";
}

/** `fits` in src-tauri/src/controls/keys.rs. */
export function fits(action: string, key: string): boolean {
  if (["F10", "0x5B", "0x5C"].includes(key)) return false;
  const kind = takes(action);
  return kind === "all" || !(isWheel(key) || (kind === "keys" && isMouse(key)));
}

export const same = (a: readonly string[] = [], b: readonly string[] = []) => a.join() === b.join();
export const isChanged = (keys: Keys, action: string) => !same(keys[action], defaults[action]);

/** BoundKey::overlaps compares positions when both are exact and plain names otherwise. */
export function overlaps(a: string, b: string): boolean {
  if (a === b) return true;
  if (!a.includes(":") && !b.includes(":")) return false;
  const [left, scan] = a.split(":");
  const [right, other] = b.split(":");
  return scan && other ? scan === other : left === right;
}

/**
 * The other actions a key has where `action` counts too: `Bindings::conflicts` of the engine. What the standard keys
 * share on purpose, such as Space for jumping and the handbrake, is none.
 */
export function sharedWith(keys: Keys, action: string, key: string): string[] {
  return Object.keys(defaults).filter((other) => {
    if (other === action || !(contexts[action]! & contexts[other]!)) return false;
    return keys[other]?.some((bound) => {
      if (!overlaps(key, bound)) return false;
      const plain = bound.split(":")[0]!;
      return !(defaults[action]?.includes(plain) && defaults[other]?.includes(plain));
    });
  });
}

/** Keys that do something of their own while the game runs, which a binding does not end. */
export const reserved: readonly string[] = ["F1", "F8", "F11", "0xDB", "0xDD"];

/** The new keys of `action`: `key` in the place of `old`, or behind the others. */
export function withKey(keys: readonly string[], key: string, old: string | undefined): string[] {
  const at = old === undefined ? -1 : keys.indexOf(old);
  return at < 0 ? [...keys, key] : keys.with(at, key);
}

/** Whether what was typed fits an action or one of its keys. Every word counts, as in the search of the settings. */
export function matches(query: string, action: string, keyTexts: readonly string[]): boolean {
  const all = ` ${normalize([actionName(action), actionAbout(action), ...keyTexts].join(" "))}`;
  // A single letter is a key, not a part of every other word.
  return normalize(query)
    .split(" ")
    .every((word) => (word.length === 1 ? ` ${all} `.includes(` ${word} `) : all.includes(word)));
}

/** The engine's number for 100%. */
const STANDARD_SPEED = 0.0015;
/** What the slider has, in percent. */
export const speeds: readonly string[] = [20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 175, 200, 250, 300, 400, 500, 750, 1000].map((n) => `${n}%`);
export const speedOf = (sensitivity: number) => `${Math.round((sensitivity / STANDARD_SPEED) * 100)}%`;
export const sensitivityOf = (speed: string) => (Number.parseInt(speed) / 100) * STANDARD_SPEED;

/** `steps` with a value that somebody set elsewhere in its place. */
export function stepsWith(steps: readonly string[], value: string): readonly string[] {
  if (steps.includes(value)) return steps;
  return [...steps, value].sort((a, b) => Number.parseInt(a) - Number.parseInt(b));
}
