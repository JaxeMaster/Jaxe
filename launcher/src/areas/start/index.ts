import type { App } from "../../app.ts";
import { t } from "../../state/i18n.ts";
import type { Area, Tool } from "../area.ts";

/** Another start of the game, which does not end one that runs. */
const starts = (action: "start.preview" | "start.resume"): Tool => ({
  run: (app) => app.job(action),
  blocked: (app) => (app.facts.known.game?.running ? t("msg.repairBusy") : undefined),
});

/** What was changed in the game's own menu shows as soon as the player is back in this window. */
function sync(app: App): void {
  if (app.settings.state !== "none") void app.run("start.sync");
}

export const area: Area = {
  tools: {
    "Preview Launch": starts("start.preview"),
    "Resume Previous Launch": starts("start.resume"),
  },
  start(app, signal) {
    window.addEventListener("focus", () => sync(app), { signal });
    sync(app);
    const news = app.jobs.subscribe((job) => {
      // Play without a game: the page with the folder says what to do.
      const folder = app.facts.known.game?.folder;
      if (job.type === "started" && job.name === "start.play" && folder && folder !== "ok") app.show("Play");
    });
    signal.addEventListener("abort", news);
  },
};
