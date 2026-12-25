// What the window looks like: the built-in theme of the settings, the player's own that is on or on trial, or the one in
// the editor.
import type { App } from "../../app.ts";
import type { FactStore } from "../../state/facts.ts";
import { applyTheme, type CustomTheme } from "../../theme/theme.ts";
import type { Themes } from "./facts.ts";

/** A change of the setting and of the fact that belong together arrive one after the other. */
const TOGETHER = 40;

let known = (): [setting: string, themes: Themes | undefined] => ["Red", undefined];
/** Whether the theme on the page has css of its own. */
let css = false;
/** What is in the editor. */
let draft: CustomTheme | undefined;
/** The player went back to a built-in theme, and the backend has not said yet that no other is on. */
let off = false;
/** The trial that is over, until the backend has heard of it. */
let refused = 0;
/** No css of a theme counts, whatever is shown. */
let bare = false;
let stopped = () => {};
let timer: ReturnType<typeof setTimeout> | undefined;
let frame = 0;

/** The built-in theme, and the own one over it if there is one to show. `ended`: the number of a trial that is over. */
export function choose(setting: string, themes: Themes | undefined, editing?: CustomTheme, ended = 0): [name: string, custom?: CustomTheme] {
  if (editing) return [editing.base, editing];
  const own = themes?.theme;
  if (!own || (themes.trial && themes.trial.number === ended)) return [setting];
  // One is on only while the setting is its base. A trial does not touch the setting.
  return themes.trial || own.base.toLowerCase() === setting.toLowerCase() ? [own.base, own] : [setting];
}

function show(): void {
  clearTimeout(timer);
  cancelAnimationFrame(frame);
  const [setting, themes] = known();
  const [name, own] = choose(setting, off ? undefined : themes, draft, refused);
  css = own?.css !== undefined;
  applyTheme(name, themes?.look ?? "redline", own && bare ? { ...own, css: undefined } : own);
}

/** Takes the css of the theme away until `putCss`. False when there is none. */
export function takeCss(): boolean {
  if (!css) return false;
  bare = true;
  show();
  // A transition the css began can go on without it, and keep what it had made of the page.
  for (const animation of document.getAnimations()) animation.cancel();
  return true;
}

export function putCss(): void {
  if (!bare) return;
  bare = false;
  show();
}

/** `atOnce` for what the player does here. */
export function showTheme(atOnce: boolean): void {
  clearTimeout(timer);
  if (atOnce) show();
  else timer = setTimeout(show, TOGETHER);
}

function heard(): void {
  const [, themes] = known();
  if (!themes?.trial && !themes?.active) off = false;
}

/** Before the window is built. Follows what the backend says from then on. */
export function startLook(facts: FactStore, setting: () => string): void {
  known = () => [setting(), facts.known.themes];
  facts.subscribe((name) => {
    if (name !== "themes") return;
    heard();
    showTheme(false);
  });
  show();
}

/** Shows what is in the editor, at most once for each picture on the screen. Without one, what is on. */
export function preview(theme: CustomTheme | undefined): void {
  draft = theme;
  cancelAnimationFrame(frame);
  frame = requestAnimationFrame(show);
}

/** Runs when the preview ends without the editor asking for it. */
export const whenStopped = (run: () => void): void => void (stopped = run);

/** Back to what is on, while the editor stays open. */
export function stop(): void {
  const wasOn = draft !== undefined;
  draft = undefined;
  show();
  if (wasOn) stopped();
}

/** The player did not keep the theme of this trial. The backend may take a moment to say so too. */
export function refuse(number: number): void {
  refused = number;
  stop();
}

/** The player picked one of their own, so they are welcome again. */
export const allowOwn = (): void => void (off = false);

/** Turns the player's own theme off, here at once. Its file stays. */
export async function ownOff(app: App, action: (app: App) => Promise<unknown>): Promise<void> {
  off = true;
  stop();
  if ((await action(app)) !== undefined) heard();
}

/**
 * Ctrl+Shift+F8, and a pick of a built-in theme: also while jaxe.ini cannot be saved. If the backend refuses, the
 * window at least looks as it should.
 */
export const resetLook = (app: App): Promise<void> => ownOff(app, () => app.run("themes.reset"));
