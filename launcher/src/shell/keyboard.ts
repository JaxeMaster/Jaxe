import { schema } from "../state/schema.ts";

export interface Shortcuts {
  search(): void;
  /** Esc outside a list or a dialog. */
  leave(): void;
  play(): void;
  /** Opens the page this many places further, around the end. */
  step(by: 1 | -1): void;
  show(page: string): void;
  /** Back to a built-in theme, for when nothing can be seen any more. */
  plainTheme(): void;
}

/** Outside a shadow tree, such as the theme editor's, only the first of the path is what has the focus. */
const isTyping = (event: Event) => {
  const [target] = event.composedPath();
  return (target instanceof HTMLInputElement && target.type === "text") || target instanceof HTMLTextAreaElement;
};

/** The launcher's keys. The ones a browser would act on by itself (reload, print, find) do nothing else here. */
export function startKeyboard(shortcuts: Shortcuts, signal: AbortSignal): void {
  // Before anything else can take it, and also in dialogs.
  addEventListener(
    "keydown",
    (event) => {
      if (event.key !== "F8" || !event.ctrlKey || !event.shiftKey) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      if (!event.repeat) shortcuts.plainTheme();
    },
    { signal, capture: true },
  );
  document.addEventListener(
    "keydown",
    (event) => {
      const { key, ctrlKey: ctrl, shiftKey: shift, altKey: alt, metaKey: meta } = event;
      const letter = key.toLowerCase();
      const own = (action?: () => void) => {
        event.preventDefault();
        action?.();
      };
      const inDialog = document.querySelector("dialog[open]") !== null;
      if ((ctrl && !alt && ["r", "p", "g", "u", "s", "o", "j"].includes(letter)) || ["F3", "F7"].includes(key)) return own();
      if (inDialog) return key === "F5" || (ctrl && (letter === "f" || letter === "k")) ? own() : undefined;
      if (event.defaultPrevented) return;
      if (key === "Escape") return own(shortcuts.leave);
      if (key === "F5" || (ctrl && key === "Enter")) return own(shortcuts.play);
      if (ctrl && key === "Tab") return own(() => shortcuts.step(shift ? -1 : 1));
      if (ctrl && !alt && !shift && (letter === "f" || letter === "k")) return own(shortcuts.search);
      if (isTyping(event) || ctrl || shift || alt || meta) return;
      // The row above the letters by its place: a French keyboard types a digit there with Shift only.
      const digit = /^Digit([1-8])$/.exec(event.code)?.[1] ?? /^[1-8]$/.exec(key)?.[0];
      const page = digit ? schema.pages[Number(digit) - 1] : undefined;
      if (page) own(() => shortcuts.show(page.key));
    },
    { signal },
  );
  // The web view's own menu offers to reload and to save the page. Text boxes keep theirs, for the clipboard.
  document.addEventListener("contextmenu", (event) => !isTyping(event) && event.preventDefault(), { signal });
}
