import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { h } from "../../dom.ts";
import { item, itemList, panel } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type { Area } from "../area.ts";
import { hardwareCard } from "../hardware/card.ts";
import { tuneCard } from "../tune/card.ts";
import { everydaySection } from "./everyday.ts";
import { folderCard } from "./folder.ts";
import { startGamepad } from "./gamepad.ts";
import { profileSection } from "./profiles.ts";
import { sessionCard } from "./session.ts";
import { setupsCard } from "./setups.ts";

/** Also what the search shows for it. */
export function quickSetup(app: App): View {
  const detect = button({ text: t("ui.detectBtn"), click: () => void app.job("hardware.detect") });
  const tune = tuneCard(app);
  return {
    element: panel(t("sec.Quick setup"), itemList(item({ glyph: "E81D", title: t("play.detect"), text: t("ui.detectDesc"), tone: "accent", end: [detect] }), tune.element)),
    sync: () => {
      detect.disabled = !app.settings.editable;
      tune.sync();
    },
    close: () => tune.close?.(),
  };
}

/** Two columns where there is room. */
const columns = (...parts: View[][]): HTMLElement => h("div", { class: "play-columns" }, ...parts.map((views) => h("div", {}, ...views.map((view) => view.element))));

function page(app: App): View {
  const [folder, hardware, profiles, everyday, quick, session, setups] = [folderCard(app), hardwareCard(app), profileSection(app), everydaySection(app), quickSetup(app), sessionCard(app), setupsCard(app)];
  const views = [folder, hardware, profiles, everyday, quick, session, setups];
  return {
    element: h("div", { class: "play-page" }, columns([folder], [hardware]), profiles.element, everyday.element, columns([quick, session], [setups])),
    sync: () => views.forEach((view) => view.sync()),
    close: () => views.forEach((view) => view.close?.()),
  };
}

/** Counts the cache and the mods again when that can have changed: Update-Status and where jaxe.ps1 calls it. */
function watchFiles(app: App, signal: AbortSignal): void {
  const look = (again: boolean) => {
    if (app.settings.state !== "none") void app.run("play.look", { again });
  };
  let running = app.facts.known.game?.running ?? false;
  addEventListener("focus", () => look(false), { signal });
  const facts = app.facts.subscribe((name) => {
    if (name !== "game") return;
    const before = running;
    running = app.facts.known.game?.running ?? false;
    if (before && !running) look(false);
  });
  const jobs = app.jobs.subscribe((news) => {
    if (news.type === "ended" && news.name.startsWith("shaders.")) look(true);
  });
  signal.addEventListener("abort", () => (facts(), jobs()));
}

export const area: Area = {
  pages: { Play: page },
  start: (app, signal) => {
    watchFiles(app, signal);
    startGamepad(app, signal);
  },
};
