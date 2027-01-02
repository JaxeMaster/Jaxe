// The help panel beside the settings: what the setting under the pointer or the focus does, what it is set to and what
// it was by default.
import type { App } from "../app.ts";
import { button } from "../controls/button.ts";
import { setTip } from "../controls/tooltip.ts";
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { openSwitchesGuide } from "../pages/guides.ts";
import { choiceText, helpParagraphs, t } from "../state/i18n.ts";
import { PROFILE, standsFor } from "../state/profile.ts";
import { baseOf, isOther, resets, shown } from "../state/rules.ts";
import { rows } from "../state/schema.ts";
import { changesFor } from "../state/values.ts";

/** `from`: the choice that leads to the value, when that is not the value itself. */
function valueBox(name: string, text: string, from: string, changed: boolean): HTMLElement {
  const value = h("dd", {}, text);
  setTip(value, text);
  return h("div", { class: changed ? "value-box changed" : "value-box" }, h("dt", {}, name), value, from && h("dd", { class: "value-from" }, from));
}

/** The values, the way back to the default and the help of a setting. */
export function helpDetails(app: App, key: string): HTMLElement[] {
  const { row } = rows.get(key)!;
  const world = app.world();
  const base = baseOf(row, world);
  const stands = standsFor(row, world.facts.launch);
  const { editable } = app.settings;
  const changed = isOther(row, world);
  /** A setting on the profile shows what the profile picks, not only that it does. */
  const box = (name: string, value: string, other: boolean) => {
    const own = choiceText(key, value);
    return value === PROFILE && stands ? valueBox(name, stands.text, own, other) : valueBox(name, own, "", other);
  };
  const parts: HTMLElement[] = [
    h(
      "dl",
      { class: "values" },
      box(t("ui.now"), shown(row, world), changed),
      box(t("ui.default"), key === "Language" ? "English" : base, false),
    ),
  ];
  if (editable && resets(row, world)) {
    parts.push(button({ text: t("ui.resetSetting"), glyph: "E777", class: "wide reset", click: () => app.edit(changesFor(row, base)) }));
  }
  parts.push(h("div", { class: "help" }, ...helpParagraphs(key).map((text) => h("p", {}, text))));
  if (key === "Extra") parts.push(button({ text: t("btn.switches"), glyph: "E8FD", click: () => openSwitchesGuide(app) }));
  return parts;
}

export function inspector(app: App) {
  const body = h("div", { class: "inspector-body" });
  const element = h("aside", { class: "inspector", attrs: { "aria-label": t("ui.helpTitle"), tabindex: -1 } }, body);
  let key: string | undefined;

  const idle = () => [
    h("h2", { class: "inspector-title idle" }, t("ui.helpTitle")),
    h("p", { class: "inspector-idle" }, t("ui.helpIdle")),
    h(
      "ul",
      { class: "tips" },
      ...[
        ["E8FB", "ui.tipProfile"],
        ["E91F", "ui.tipDot"],
        ["E721", "ui.tipSearch"],
      ].map(([glyph, text]) => h("li", {}, icon(glyph!, 16), h("span", {}, t(text!)))),
    ),
  ];

  const draw = () => {
    const placed = key ? rows.get(key) : undefined;
    if (!placed) return body.replaceChildren(...idle());
    body.replaceChildren(
      h("p", { class: "inspector-page" }, t(`nav.${placed.page.key}`)),
      h("h2", { class: "inspector-title" }, t(`lbl.${key}`)),
      ...helpDetails(app, key!),
    );
  };

  return {
    element,
    show: (next: string | undefined) => {
      if (next === key && body.childElementCount) return;
      key = next;
      element.scrollTop = 0;
      draw();
    },
    /** Draws again when a value it shows changed, and keeps the focus on "Back to default" from getting lost. */
    sync: (changed: ReadonlySet<string>) => {
      if (!key || (changed.size && !changed.has(key) && !(key === "Resolution" && changed.has("Ultrawide")))) return;
      const focused = body.contains(document.activeElement);
      draw();
      if (focused) element.focus();
    },
  };
}
