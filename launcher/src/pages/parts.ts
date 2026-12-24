// The parts the areas build their cards and dialogs from, so all of them look alike. Styles: src/styles/parts.css.
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { upper } from "../state/i18n.ts";

type Child = Node | string | false | null | undefined;

/** A heading with a padded card under it. */
export function panel(title: string, ...children: Child[]): HTMLElement {
  return h("section", { class: "section" }, title !== "" && h("h2", { class: "eyebrow" }, upper(title)), h("div", { class: "card panel" }, ...children));
}

export type Tone = "plain" | "good" | "warn" | "bad" | "accent";

/** A word or two about a state. */
export const chip = (text: string, tone: Tone = "plain"): HTMLElement => h("span", { class: `chip ${tone}` }, text);

/** Names with values: what a card knows. */
export function factList(entries: readonly (readonly [name: string, value: Child])[]): HTMLElement {
  return h("dl", { class: "facts" }, ...entries.map(([name, value]) => h("div", {}, h("dt", {}, name), h("dd", {}, value))));
}

/** Buttons beside each other. */
export const actionRow = (...buttons: (HTMLElement | false)[]): HTMLElement => h("div", { class: "action-row" }, ...buttons);

/** An icon with a title and a line under it, and buttons at the end: one entry of a list, or the head of a card. */
export function item({ glyph, title, text, tone = "plain", end = [] }: { glyph?: string; title: Child; text?: Child; tone?: Tone; end?: (HTMLElement | false)[] }): HTMLElement {
  return h(
    "div",
    { class: "item" },
    glyph ? h("span", { class: `item-icon ${tone}` }, icon(glyph, 18)) : null,
    h("div", { class: "item-text" }, h("div", { class: "item-title" }, title), text ? h("div", { class: "item-about" }, text) : null),
    end.length > 0 && h("div", { class: "action-row" }, ...end),
  );
}

/** Entries under each other with lines between them. */
export const itemList = (...items: HTMLElement[]): HTMLElement => h("div", { class: "item-list" }, ...items);

/** A remark with an icon. */
export const note = (text: Child, tone: Tone = "plain", glyph = tone === "warn" || tone === "bad" ? "E7BA" : "E946"): HTMLElement => h("div", { class: `note ${tone}` }, icon(glyph, 16), h("div", {}, text));
