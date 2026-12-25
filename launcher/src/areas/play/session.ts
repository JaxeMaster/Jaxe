// How the last game ran (Set-LastSessionCard).
import type { App } from "../../app.ts";
import { h } from "../../dom.ts";
import { note, panel } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type { Session } from "./facts.ts";
import { dayAndClock, sessionTip } from "./texts.ts";

const stat = (name: string, value: string, about: string, warn = false): HTMLElement =>
  h("div", {}, h("dt", {}, name), h("dd", { class: warn ? "play-stat warn" : "play-stat" }, value), h("dd", { class: "play-stat-about" }, about));

function content(session: Session | null): HTMLElement[] {
  if (!session) return [h("p", { class: "play-none" }, t("ui.lsNone"))];
  const { avg, busy, freezes, hitches } = session;
  const frozen =
    hitches === null
      ? stat(t("ui.lsFreezes"), String(freezes), t("ui.lsFreezesSub"), freezes > 2)
      : stat(t("play.hitches"), `${hitches} / ${freezes}`, t("ui.lsAvgSub"), freezes > 2);
  return [
    h(
      "dl",
      { class: "play-stats" },
      stat(t("ui.lsPlayed"), t("ui.runMin", session.minutes), dayAndClock(session.when)),
      stat(t("ui.lsAvg"), t("play.fps", avg), t("ui.lsAvgSub")),
      stat(t("ui.lsBusy"), busy ? t("play.fps", busy) : "-", t("ui.lsBusySub")),
      frozen,
    ),
    note(sessionTip(session)),
  ];
}

export function sessionCard(app: App): View {
  const body = h("div", { class: "play-session" });
  let drawn: unknown;
  return {
    element: panel(t("sec.Last session"), body),
    sync: () => {
      const known = app.facts.known.lastSession;
      // Empty until the log is read, as reading a long one takes a moment.
      if (!known || known === drawn) return;
      drawn = known;
      body.replaceChildren(...content(known.session));
    },
  };
}
