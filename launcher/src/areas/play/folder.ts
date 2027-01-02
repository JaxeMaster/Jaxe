// The game folder with the state of everything: what a new player sees first (Update-Folder).
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { setTip } from "../../controls/tooltip.ts";
import { h } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { actionRow, note, panel, type Tone } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import { done } from "./reply.ts";
import { clock, statusText } from "./texts.ts";

interface Looks {
  glyph: string;
  tone: Tone;
  title: string;
  text: string;
}

function looks(app: App, ok: boolean): Looks {
  const { game, gameFolder } = app.facts.known;
  if (game?.running) return { glyph: "E7FC", tone: "accent", title: t("ui.runTitle"), text: t("ui.runSub", clock(game.since ?? Date.now())) };
  if (ok) return { glyph: "E73E", tone: "good", title: t("ui.ready"), text: t("ui.readySub", gameFolder!.exe) };
  return { glyph: "E8B7", tone: "accent", title: t("ui.setup"), text: t("ui.setupSub") };
}

export function folderCard(app: App): View {
  const sign = h("span");
  const title = h("p", { class: "play-title" });
  const text = h("p", { class: "play-sub" });
  const path = h("p", { class: "play-path mono" });
  const about = h("div");
  const browse = () => void app.job("play.browse");
  const choose = button({ text: t("ui.choose"), glyph: "E8B7", look: "accent", click: browse });
  const other = button({ text: t("play.browse"), glyph: "E8B7", click: browse });
  const openGame = button({ text: t("play.openGame"), look: "ghost", click: () => void done(app.run("play.openGame")) });
  const openSaves = button({ text: t("play.openSaves"), look: "ghost", click: () => void app.job("play.openSaves") });
  const status = h("p", { class: "play-status" });
  const body = h(
    "div",
    { class: "play-folder" },
    h("div", { class: "item play-state", attrs: { role: "status" } }, sign, h("div", { class: "item-text" }, title, text)),
    path,
    about,
    actionRow(choose, other, openGame, openSaves),
    status,
  );
  let drawn = "";

  return {
    element: panel(t("play.gameFolder"), body),
    sync() {
      const { gameFolder: folder, playStatus } = app.facts.known;
      // Nothing is said before it is known, or "setup needed" would flash up at every start.
      body.classList.toggle("unknown", !folder);
      if (!folder) return;
      const ok = folder.state === "ok";
      const { glyph, tone, title: name, text: line } = looks(app, ok);
      const next = JSON.stringify([folder, glyph, line]);
      if (next !== drawn) {
        drawn = next;
        sign.className = `item-icon ${tone}`;
        sign.replaceChildren(icon(glyph, 20));
        title.textContent = name;
        text.textContent = line;
        path.textContent = folder.path;
        path.hidden = !folder.path;
        about.replaceChildren(ok ? note(t("ui.folderFound", folder.exe, folder.id), "good", "E73E") : note(t("ui.folderMissing"), "warn"));
        about.hidden = folder.state === "none";
      }
      // One that has the focus must not vanish under it: both open the same dialog.
      const focused = [choose, other].includes(document.activeElement as HTMLButtonElement);
      choose.hidden = ok;
      other.hidden = !ok;
      if (focused) (ok ? other : choose).focus();
      openGame.hidden = openSaves.hidden = !ok;
      choose.disabled = other.disabled = !app.settings.editable;

      status.hidden = !playStatus;
      if (!playStatus) return;
      const { text: lines, more } = statusText(playStatus);
      status.textContent = lines;
      setTip(status, more);
    },
  };
}
