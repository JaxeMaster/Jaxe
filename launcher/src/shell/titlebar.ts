import type { Frame } from "../bridge/index.ts";
import { button } from "../controls/button.ts";
import { setTip } from "../controls/tooltip.ts";
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { t } from "../state/i18n.ts";

const PAUSE = 65;

export interface TitlebarOptions {
  frame: Frame;
  preview: boolean;
  /** Called shortly after typing stops, and at once when the box is emptied. */
  search(query: string): void;
  toast(text: string, glyph?: string): void;
  /** Ends with the window's contents. */
  signal: AbortSignal;
}

/** The search box and the window buttons. The rest of the bar moves the window. */
export function titlebar({ frame, preview, search, toast, signal }: TitlebarOptions) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const typed = () => {
    box.classList.toggle("filled", input.value !== "");
    clearTimeout(timer);
    if (input.value.trim()) timer = setTimeout(() => search(input.value), PAUSE);
    else search("");
  };
  const input = h("input", {
    attrs: { type: "text", "aria-label": t("search.placeholder").replace(/\.+$/, ""), placeholder: t("search.placeholder"), spellcheck: "false", autocomplete: "off", "aria-keyshortcuts": "Control+K Control+F" },
    oninput: typed,
  });
  const set = (text: string) => {
    input.value = text;
    typed();
  };
  const box = h(
    "div",
    { class: "search", attrs: { role: "search" }, onclick: () => input.focus() },
    icon("E721", 18),
    input,
    h("kbd", { attrs: { "aria-hidden": "true" } }, "Ctrl K"),
    button({ glyph: "E711", label: t("app.clearSearch"), look: "ghost", class: "square search-clear", click: () => (set(""), input.focus()) }),
  );

  const act = (action: () => void) => () => (frame.native ? action() : toast(t("app.previewWindow"), "E946"));
  const windowButton = (name: string, glyph: string, label: string, action: () => void) =>
    h("button", { class: `window-button ${name}`, attrs: { type: "button", "aria-label": label }, onclick: act(action) }, icon(glyph, 16));
  const maximize = windowButton("maximize", "E922", t("app.maximize"), () => frame.toggleMaximize());
  frame.onMaximized((maximized) => {
    maximize.replaceChildren(icon(maximized ? "E923" : "E922", 16));
    maximize.setAttribute("aria-label", t(maximized ? "app.restore" : "app.maximize"));
  }, signal);

  const label = h("span", { class: "preview-label" }, t("app.preview"));
  setTip(label, t("app.previewTip"));
  const element = h(
    "header",
    { class: "titlebar", attrs: { "data-tauri-drag-region": true } },
    box,
    preview && label,
    h(
      "div",
      { class: "window-buttons" },
      windowButton("minimize", "E921", t("app.minimize"), () => frame.minimize()),
      maximize,
      windowButton("close", "E8BB", t("app.dialogClose"), () => frame.close()),
    ),
  );

  return {
    element,
    query: () => input.value,
    /** Empties the box without searching: the caller already shows something else. */
    clear: () => {
      clearTimeout(timer);
      input.value = "";
      box.classList.remove("filled");
    },
    restore: set,
    focus: () => {
      input.focus();
      input.select();
    },
    isFocused: () => document.activeElement === input,
  };
}
