// One setting on a page: its name, the first sentence of its help, and its control.
import type { App } from "../app.ts";
import { each } from "../areas/index.ts";
import { button } from "../controls/button.ts";
import { combo } from "../controls/combo.ts";
import { segmented, swatches } from "../controls/radio.ts";
import { slider } from "../controls/slider.ts";
import { switchesBox } from "../controls/switches.ts";
import { toggle } from "../controls/toggle.ts";
import { setTip } from "../controls/tooltip.ts";
import type { Control, ControlOptions } from "../controls/types.ts";
import { h, newId } from "../dom.ts";
import { helpParagraphs, hint, t } from "../state/i18n.ts";
import { PROFILE, standsFor } from "../state/profile.ts";
import type { Row } from "../state/schema.ts";
import { availability, isChanged, offered, shown, visible } from "../state/rules.ts";
import { choices, isOn, picked } from "../state/values.ts";
import { openSwitchesGuide } from "./guides.ts";
import { helpDetails } from "../shell/inspector.ts";

export interface View {
  element: HTMLElement;
  /** Shows the settings as they are now. */
  sync(): void;
  /** Ends what it started, before it is taken away. */
  close?(): void;
}

/** Shows only the choices that can be picked now. */
function offering(app: App, row: Row, own: Control): Control {
  let last: readonly string[] = [];
  return {
    ...own,
    show: (value, choices, stands) => {
      const now = offered(row, choices, app.world());
      // The same list as before does not close one that is open.
      if (now.join("\n") !== last.join("\n")) last = now;
      own.show(value, last, stands);
    },
  };
}

function control(app: App, row: Row, options: ControlOptions): Control {
  switch (row.kind) {
    case "toggle":
      return toggle(options);
    case "seg":
      return offering(app, row, segmented(options));
    case "swatch":
      return swatches(options);
    case "slider":
      return slider(options);
    case "combo":
      return offering(app, row, combo(options));
    case "text":
      return switchesBox(options, () => openSwitchesGuide(app));
  }
}

/** Where the help panel has no room, each row can unfold its own: the button, the help, and what keeps it current. */
export function rowHelp(app: App, key: string): { more: HTMLElement; help: HTMLElement; sync(line: HTMLElement): void } {
  const help = h("div", { class: "row-help", attrs: { id: newId("help") } });
  const more = button({ glyph: "E946", label: t("app.help"), look: "ghost", class: "square row-more", click: () => unfold(help.hidden) });
  more.setAttribute("aria-controls", help.id);
  const fill = () => void (help.hidden || help.replaceChildren(...helpDetails(app, key)));
  const unfold = (open: boolean) => {
    help.hidden = !open;
    more.setAttribute("aria-expanded", String(open));
    fill();
  };
  unfold(false);
  return {
    more,
    help,
    sync: (line) => {
      fill();
      // Auto-hide help: no panel, the help is a tooltip on the row instead.
      if (isOn(app.settings.values, "AutoHideHelp")) line.dataset.tip = [t(`lbl.${key}`), ...helpParagraphs(key)].join("\n\n");
      else delete line.dataset.tip;
    },
  };
}

export function settingRow(app: App, row: Row): View {
  const [label, about] = [newId("label"), newId("hint")];
  const input = control(app, row, {
    key: row.key,
    choices: row.choices,
    labelledBy: label,
    describedBy: about,
    pick: (choice) => app.edit(picked(row, choice)),
  });
  const dot = h("span", { class: "dot", attrs: { role: "img", "aria-label": t("ui.changed") } });
  setTip(dot, t("ui.changed"));
  const name = h("span", { attrs: { id: label } });
  const line = h("p", { class: "row-hint", attrs: { id: about } });

  const profile = h("p", { class: "row-profile", attrs: { hidden: true } });

  const own = rowHelp(app, row.key);
  // Every row's button has the same name; this says whose help it is.
  own.more.setAttribute("aria-describedby", label);
  const under = each("under", row.key).map((extra) => extra(app));

  const element = h(
    "div",
    { class: "row", attrs: { "data-key": row.key }, onpointerenter: () => app.describe(row.key), onfocusin: () => app.describe(row.key) },
    h("div", { class: "row-text" }, h("div", { class: "row-name" }, dot, name), line),
    h("div", { class: "row-control" }, input.element, row.choices.includes(PROFILE) && profile),
    own.more,
    own.help,
    ...under.map((view) => view.element),
  );

  return {
    element,
    sync: () => {
      const world = app.world();
      element.hidden = !visible(row, world);
      if (element.hidden) return;
      const { values, editable } = app.settings;
      const { enabled, why } = availability(row, world);
      const text = why ? t(why) : hint(row.key);
      dot.hidden = !isChanged(row, world);
      name.textContent = t(`lbl.${row.key}`);
      line.textContent = text;
      line.hidden = !text;
      // Why a setting is as it is shows in full; only a hint has its long form in the help.
      line.classList.toggle("whole", !!why);
      const stands = standsFor(row, world.facts.launch);
      const value = shown(row, world);
      const follows = value === PROFILE;
      input.show(value, choices(row, values), stands);
      // A list and a slider that follow the profile show a value of their own themselves.
      profile.hidden = !stands || (follows && row.kind !== "seg" && stands.value !== undefined);
      profile.classList.toggle("on", follows);
      profile.textContent = stands ? t("profile.row", stands.text) : "";
      input.enable(enabled && editable);
      own.sync(element);
      for (const view of under) view.sync();
    },
    close: () => under.forEach((view) => view.close?.()),
  };
}
