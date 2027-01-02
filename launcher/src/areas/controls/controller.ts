// The controller: which of its buttons the game gets for which, its vibration and its sticks.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { combo } from "../../controls/combo.ts";
import { ask } from "../../controls/dialog.ts";
import { segmented } from "../../controls/radio.ts";
import { slider } from "../../controls/slider.ts";
import { h, newId } from "../../dom.ts";
import { section } from "../../pages/page.ts";
import { note } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type { Pad, PadLayout } from "./facts.ts";
import { choiceRow } from "./keyboard.ts";
import { actionName, actionOf, padButtons, stepsWith } from "./rules.ts";

const layouts: Readonly<Record<string, PadLayout>> = { Auto: "auto", Xbox: "xbox", PlayStation: "playstation" };
const percents = (last: number, step: number) => Array.from({ length: last / step + 1 }, (_, i) => `${i * step}%`);

/** A button as the pad has it. Both names while nobody knows which pad it is. */
function padName({ xbox, playstation }: (typeof padButtons)[number], layout: PadLayout): string {
  if (layout === "auto" && xbox !== playstation) return `${xbox} / ${playstation}`;
  return layout === "playstation" ? playstation : xbox;
}

export function controllerView(app: App): View {
  const pad = (): Pad | null => app.facts.known.controls?.pad ?? null;
  const isLocked = () => !!app.facts.known.game?.running || !pad();
  const change = (input: object) => app.run("controls.pad", input);

  const rows = padButtons.map((target, i): View => {
    const [label, hint] = [newId("pad"), newId("pad-hint")];
    const about = h("p", { class: "row-hint whole", attrs: { id: hint } });
    const dot = h("span", { class: "dot", attrs: { role: "img", "aria-label": t("ui.changed") } });
    let names: string[] = [];
    const list = combo({ key: "", choices: [], labelledBy: label, describedBy: hint, deliberate: true, pick: (text) => void change({ swap: [target.id, padButtons[names.indexOf(text)]!.id] }) });
    return {
      element: h("div", { class: "row" }, h("div", { class: "row-text" }, h("div", { class: "row-name" }, dot, h("span", { attrs: { id: label } }, actionName(actionOf(target.id)))), about), h("div", { class: "row-control" }, list.element)),
      sync: () => {
        const now = pad();
        const layout = now?.layout ?? "auto";
        const next = padButtons.map((one) => padName(one, layout));
        if (next.join() !== names.join()) names = next;
        about.textContent = t("controls.pad.game", padName(target, layout));
        const source = now?.buttons[i] ?? target.id;
        dot.hidden = source === target.id;
        list.show(names[padButtons.findIndex(({ id }) => id === source)]!, names);
        list.enable(!isLocked());
      },
    };
  });

  // One write for a pull at a slider, not one for each step.
  const pulled = (title: string, about: string, steps: readonly string[], read: (pad: Pad) => number, name: "vibration" | "deadZone", first: number): View => {
    let wanted: string | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const now = () => `${pad() ? read(pad()!) : first}%`;
    const row = choiceRow(app, {
      title,
      about,
      control: slider,
      choices: () => stepsWith(steps, now()),
      value: () => wanted ?? now(),
      isLocked,
      pick: (value) => {
        wanted = value;
        row.sync();
        clearTimeout(timer);
        timer = setTimeout(async () => {
          await change({ [name]: Number.parseInt(value) });
          if (wanted === value) wanted = undefined;
          row.sync();
        }, 400);
      },
    });
    return row;
  };
  const feel = section("", [
    choiceRow(app, {
      title: t("controls.pad.names"),
      about: t("controls.pad.namesAbout"),
      control: segmented,
      choices: () => Object.keys(layouts),
      value: () => Object.keys(layouts).find((name) => layouts[name] === (pad()?.layout ?? "auto"))!,
      isLocked,
      pick: (name) => void change({ layout: layouts[name] }),
    }),
    pulled(t("controls.pad.vibration"), t("controls.pad.vibrationAbout"), percents(200, 25), (own) => own.vibration, "vibration", 100),
    pulled(t("controls.pad.dead"), t("controls.pad.deadAbout"), percents(30, 5), (own) => own.deadZone, "deadZone", 0),
  ]);
  const buttons = section("", rows);
  const reset = button({
    text: t("controls.pad.reset"),
    glyph: "E777",
    look: "ghost",
    click: async () => {
      if ((await ask(t("controls.pad.resetAsk"))) && (await change({ reset: true })) !== undefined) app.toast(t("controls.pad.resetDone"), "E777");
    },
  });
  const [running, noGame] = [note(t("controls.running")), note(t("controls.pad.noGame"))];
  return {
    element: h("div", {}, h("p", { class: "keys-about" }, t("controls.pad.about")), h("div", { class: "keys-notes" }, running, noGame), feel.element, buttons.element, reset),
    sync: () => {
      running.hidden = !app.facts.known.game?.running;
      noGame.hidden = !!pad();
      feel.sync();
      buttons.sync();
      reset.disabled = isLocked();
    },
  };
}
