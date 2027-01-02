// Flicker protection: Update-FlickerCard and Invoke-FlickerChoice.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { segmented } from "../../controls/radio.ts";
import { h, newId } from "../../dom.ts";
import { actionRow } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type { FlickerAct } from "./facts.ts";
import { flickerText, flickerTitle } from "./texts.ts";

const modes = ["Auto", "Off", "Aggressive"];
const acts: FlickerAct[] = ["try", "keep", "cancel", "undo"];

export function flickerCard(app: App): View {
  const [name, about] = [newId("flicker"), newId("flicker-about")];
  const title = h("h2", { class: "item-title", attrs: { id: name } });
  const text = h("p", { class: "item-about", attrs: { id: about, role: "status" } });

  // One after the other, so that the last click is what stays.
  let last: Promise<unknown> = Promise.resolve();
  const choose = (choice: string) => {
    const key = app.facts.known.flicker?.key ?? null;
    last = last.then(() => app.run("fixes.flicker", { choice, key }));
  };
  const mode = segmented({ key: "FlickerProtection", choices: modes, labelledBy: name, describedBy: about, pick: choose });
  const buttons = acts.map((act) => ({ act, element: button({ text: t(`shadow.${act}`), click: () => choose(act) }) }));
  const row = actionRow(...buttons.map(({ element }) => element));
  const element = h("section", { class: "card panel fixes-flicker" }, h("div", { class: "fixes-flicker-head" }, title, mode.element), text, row);

  return {
    element,
    sync: () => {
      const { flicker } = app.facts.known;
      element.hidden = !flicker;
      if (!flicker) return;
      const { editable } = app.settings;
      title.textContent = flickerTitle(flicker);
      const now = flickerText(flicker);
      // Only when it is another one: a screen reader reads it out again each time it is set.
      if (text.textContent !== now) text.textContent = now;
      mode.show(flicker.mode, modes);
      mode.enable(editable);
      const focused = buttons.find(({ element: own }) => own === document.activeElement);
      for (const { act, element: own } of buttons) {
        own.hidden = !flicker.acts.includes(act);
        own.disabled = !editable;
      }
      row.hidden = !flicker.acts.length;
      // "Try next game" gives way to "Cancel test" and back.
      if (focused?.element.hidden) buttons.find(({ element: own }) => !own.hidden)?.element.focus();
    },
  };
}
