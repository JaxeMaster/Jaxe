// The game's own controls: its keys, its mouse and its controller. The Rust side is src-tauri/src/controls.
import type { App } from "../../app.ts";
import { segmented } from "../../controls/radio.ts";
import { h, newId } from "../../dom.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type { Area } from "../area.ts";
import { controllerView } from "./controller.ts";
import type {} from "./facts.ts";
import { keyboardView } from "./keyboard.ts";
import { readLetters } from "./keys.ts";
import { keyRow } from "./rows.ts";

let device = 0;

/** Under the settings of the Controls page. */
function controlsCard(app: App): View {
  const title = newId("controls");
  const views = [keyboardView(app), controllerView(app)];
  const names = [t("controls.keyboard"), t("controls.controller")];
  const label = newId("device");
  const pick = segmented({
    key: "",
    choices: names,
    labelledBy: label,
    describedBy: title,
    pick: (name) => {
      device = names.indexOf(name);
      sync();
    },
  });
  const element = h(
    "section",
    { class: "section keys-card", attrs: { "aria-labelledby": title } },
    h("div", { class: "keys-head" }, h("h2", { class: "eyebrow", attrs: { id: title } }, t("controls.title")), h("span", { attrs: { id: label, hidden: true } }, t("controls.device")), pick.element),
    ...views.map((view) => view.element),
  );

  function sync(): void {
    pick.show(names[device]!, names);
    views.forEach((view, i) => {
      view.element.hidden = i !== device;
      if (i === device) view.sync();
    });
  }

  // The player may have changed something in the game, in an editor, or their keyboard's language.
  const look = () => {
    if (app.settings.state !== "none") void app.run("controls.look");
    void readLetters().then((changed) => changed && sync());
  };
  window.addEventListener("focus", look);
  look();
  return { element, sync, close: () => window.removeEventListener("focus", look) };
}

/** What the search found, ready to change. */
function found(app: App, actions: readonly string[]): View {
  const rows = actions.map((action) => keyRow(app, action));
  return { element: h("div", { class: "card rows" }, ...rows.map((row) => row.element)), sync: () => rows.forEach((row) => row.sync()) };
}

export const area: Area = {
  below: { "Controls/Input": [controlsCard] },
  cards: { Controls: (app, cards) => found(app, cards.map(({ id }) => id.replace(/^Controls\//, ""))) },
};
