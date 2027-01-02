import { h, newId } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { t } from "../state/i18n.ts";
import { button } from "./button.ts";

export interface DialogButton {
  text: string;
  glyph?: string;
  look?: "normal" | "accent";
  /** Focused first. */
  first?: boolean;
  /** Runs instead of closing. */
  click?(): void;
}

export interface DialogOptions {
  title: string;
  width: number;
  /** Fills this height; without it the dialog is as high as its content. */
  height?: number;
  body: Node;
  buttons: DialogButton[];
  /** Closes it from outside, with -1. */
  signal?: AbortSignal;
}

const above = new Set<() => void>();

/** Runs `raise` now and whenever a dialog opened or closed, for what has to stay above all of them. Returns how to stop. */
export function stayAbove(raise: () => void): () => void {
  above.add(raise);
  raise();
  return () => above.delete(raise);
}

/** Opens a dialog over the window. Resolves with the index of the button that closed it, -1 for Esc or the cross. */
export function openDialog({ title, width, height, body, buttons, signal }: DialogOptions): Promise<number> {
  return new Promise((resolve) => {
    if (signal?.aborted) return resolve(-1);
    const id = newId("title");
    let answer = -1;
    const close = (index: number) => {
      answer = index;
      dialog.close();
    };
    const foot = buttons.map(({ text, glyph, look = "normal", first, click }, i) => {
      const element = button({ text, glyph, look, click: click ?? (() => close(i)) });
      if (first) element.setAttribute("autofocus", "");
      return element;
    });
    const cross = h("button", { class: "window-button close", attrs: { type: "button", "aria-label": t("app.dialogClose") }, onclick: () => close(-1) }, icon("E8BB", 16));
    const dialog = h(
      "dialog",
      {
        class: "dialog",
        attrs: { "aria-labelledby": id },
        onclose: () => {
          dialog.remove();
          for (const raise of above) raise();
          resolve(answer);
        },
      },
      h("header", { class: "dialog-head" }, h("h2", { attrs: { id } }, title), cross),
      h("div", { class: "dialog-body" }, body),
      h("footer", { class: "dialog-foot" }, ...foot),
    );
    dialog.style.setProperty("--width", `${width}px`);
    if (height) dialog.style.setProperty("--height", `${height}px`);
    document.body.append(dialog);
    dialog.showModal();
    for (const raise of above) raise();
    signal?.addEventListener("abort", () => dialog.open && close(-1));
  });
}

/** A yes or no question. Only the Yes button is a yes. */
export async function ask(text: string): Promise<boolean> {
  const body = h("div", { class: "question" }, h("span", { class: "question-icon" }, icon("E9CE", 22)), h("p", {}, text));
  const buttons: DialogButton[] = [{ text: t("ui.btn.Yes"), look: "accent", first: true }, { text: t("ui.btn.No") }];
  return (await openDialog({ title: "jaxe", width: 540, body, buttons })) === 0;
}
