// Keyboard and mouse: every action with its keys, and what the mouse does.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { ask } from "../../controls/dialog.ts";
import { segmented } from "../../controls/radio.ts";
import { slider } from "../../controls/slider.ts";
import { toggle } from "../../controls/toggle.ts";
import type { Control, ControlOptions } from "../../controls/types.ts";
import { h, newId } from "../../dom.ts";
import { section } from "../../pages/page.ts";
import { actionRow, note } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import { same } from "../../state/values.ts";
import type { GameControls } from "./facts.ts";
import { keyRow, locked } from "./rows.ts";
import { groups, isChanged, sensitivityOf, speedOf, speeds, stepsWith } from "./rules.ts";

interface Choice {
  title: string;
  about: string;
  /** Builds the control anew when the choices are others. */
  control(options: ControlOptions): Control;
  choices(value: string): readonly string[];
  value(): string;
  pick(value: string): void;
  isLocked?(): boolean;
}

/** A setting of the game's own files, in a row like those of the launcher. */
export function choiceRow(app: App, { title, about, control, choices, value, pick, isLocked = () => !!locked(app) }: Choice): View {
  const [label, hint] = [newId("label"), newId("hint")];
  const place = h("div", { class: "row-control" });
  let input: Control | undefined;
  let offered = "";
  return {
    element: h("div", { class: "row" }, h("div", { class: "row-text" }, h("div", { class: "row-name" }, h("span", { attrs: { id: label } }, title)), h("p", { class: "row-hint whole", attrs: { id: hint } }, about)), place),
    sync: () => {
      const now = value();
      const all = choices(now);
      if (!input || offered !== all.join()) {
        offered = all.join();
        input = control({ key: title, choices: all, labelledBy: label, describedBy: hint, pick });
        place.replaceChildren(input.element);
      }
      input.show(now, all);
      input.enable(!isLocked());
    },
  };
}

const centers = { Auto: "auto", On: "on", Off: "off" } as const;
const onOff = (on: boolean | undefined) => (on ? "On" : "Off");

function mouseRows(app: App): View[] {
  const known = () => app.facts.known.controls;
  const change = (input: Partial<GameControls>) => void app.run("controls.mouse", input);
  // The slider reports every step on its way, and each one would write the file.
  let wanted: string | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const speed = choiceRow(app, {
    title: t("controls.mouse.speed"),
    about: t("controls.mouse.speedAbout"),
    control: slider,
    choices: () => stepsWith(speeds, speedOf(known()?.sensitivity ?? sensitivityOf("100%"))),
    value: () => wanted ?? speedOf(known()?.sensitivity ?? sensitivityOf("100%")),
    pick: (value) => {
      wanted = value;
      speed.sync();
      clearTimeout(timer);
      timer = setTimeout(async () => {
        await app.run("controls.mouse", { sensitivity: sensitivityOf(value) });
        if (wanted === value) wanted = undefined;
        speed.sync();
      }, 400);
    },
  });
  const yesNo = (title: string, about: string, value: () => boolean | undefined, name: "invertY" | "menuMouse") =>
    choiceRow(app, { title, about, control: toggle, choices: () => ["Off", "On"], value: () => onOff(value()), pick: (now) => change({ [name]: now === "On" }) });
  return [
    speed,
    yesNo(t("controls.mouse.invert"), t("controls.mouse.invertAbout"), () => known()?.invertY, "invertY"),
    choiceRow(app, {
      title: t("controls.mouse.center"),
      about: t("controls.mouse.centerAbout"),
      control: segmented,
      choices: () => Object.keys(centers),
      value: () => Object.entries(centers).find(([, own]) => own === known()?.autoCenter)?.[0] ?? "Auto",
      pick: (name) => change({ autoCenter: centers[name as keyof typeof centers] }),
    }),
    yesNo(t("controls.mouse.menu"), t("controls.mouse.menuAbout"), () => known()?.menuMouse, "menuMouse"),
  ];
}

const texts = { move: "controls.group.move", act: "controls.group.act", dpad: "controls.group.dpad", stick: "controls.group.stick", light: "controls.group.light", air: "controls.group.air" } as const;

/** What the player should know before changing anything. */
function notes(app: App): HTMLElement[] {
  const { controls, game } = app.facts.known;
  if (!controls) return [];
  const { unreadable, problems, encoding, enabled } = controls;
  const list: HTMLElement[] = [];
  if (game?.running) list.push(note(t("controls.running")));
  if (unreadable) list.push(note(t("controls.unreadable"), "warn"));
  if (problems.length || encoding) {
    const repair = button({ text: t("controls.repair"), glyph: "E90F", look: "accent", click: async () => void ((await app.run("controls.repair")) !== undefined && app.toast(t("controls.repaired"))) });
    const open = button({ text: t("ctl.open"), glyph: "E70F", click: () => app.open("bindings") });
    repair.disabled = !!game?.running;
    const lines = problems.map(({ line, text }) => h("li", {}, t("controls.badLine", line, text)));
    list.push(note(h("div", {}, h("p", {}, t(problems.length ? "controls.bad" : "controls.encoding")), lines.length > 0 && h("ul", { class: "keys-bad" }, ...lines), h("p", {}, t("controls.repairAbout")), actionRow(repair, open)), "warn"));
  } else if (!enabled) {
    const on = button({ text: t("controls.turnOn"), click: () => void app.run("controls.mouse", { enabled: true }) });
    on.disabled = !!game?.running;
    list.push(note(h("div", {}, h("p", {}, t("controls.off")), actionRow(on)), "warn"));
  }
  if (same(app.settings.values.Controls ?? "", "Controller only")) list.push(note(t("controls.padOnly"), "warn"));
  return list;
}

export function keyboardView(app: App): View {
  const rows = groups.map(({ group, actions }) => ({ title: t(texts[group as keyof typeof texts]), rows: actions.map((action) => keyRow(app, action)) }));
  const mouse = mouseRows(app);
  const own = rows.map((group) => ({ ...group, view: section(group.title, group.rows) }));
  const mouseSection = section(t("controls.mouse"), mouse);
  const warnings = h("div", { class: "keys-notes" });
  const count = h("p", { class: "keys-count", attrs: { role: "status" } });
  const name = t("controls.search").replace(/\.+$/, "");
  const input = h("input", {
    class: "text",
    attrs: { type: "text", placeholder: t("controls.search"), "aria-label": name, spellcheck: "false", autocomplete: "off" },
    oninput: () => sync(),
    onkeydown: (event) => {
      if (event.key !== "Escape" || !input.value) return;
      event.preventDefault();
      input.value = "";
      sync();
    },
  });
  const reset = button({
    text: t("controls.resetAll"),
    glyph: "E777",
    look: "ghost",
    click: async () => {
      if ((await ask(t("controls.resetAsk"))) && (await app.run("controls.reset")) !== undefined) app.toast(t("controls.resetDone"), "E777");
    },
  });
  let shown = "";

  function sync(): void {
    const { controls, game } = app.facts.known;
    const state = JSON.stringify([game?.running, controls && [controls.unreadable, controls.problems, controls.encoding, controls.enabled], app.settings.values.Controls]);
    if (state !== shown) {
      shown = state;
      const list = notes(app);
      warnings.replaceChildren(...list);
      warnings.hidden = !list.length;
    }
    const query = input.value.trim();
    let found = 0;
    for (const { rows, view } of own) {
      for (const row of rows) {
        row.sync();
        if (row.filter(query)) found++;
      }
      view.element.hidden = rows.every((row) => row.element.hidden);
    }
    mouseSection.sync();
    mouseSection.element.hidden = !!query;
    const text = !query ? "" : found ? t(found === 1 ? "controls.count.one" : "controls.count.many", found) : t("controls.none");
    if (count.textContent !== text) count.textContent = text;
    reset.hidden = !controls || !Object.keys(controls.keys).some((action) => isChanged(controls.keys, action));
    reset.disabled = !!locked(app);
  }

  return {
    element: h("div", {}, h("p", { class: "keys-about" }, t("controls.about")), note(t("controls.scheme")), warnings, h("div", { class: "keys-tools" }, input, reset), count, ...own.map(({ view }) => view.element), mouseSection.element),
    sync,
  };
}
