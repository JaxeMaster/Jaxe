// Above the settings that can follow the profile: what that means, and which one it is here.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { h } from "../../dom.ts";
import { note } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type {} from "../play/facts.ts";

export function profileNote(app: App): View {
  const about = h("p", {});
  const element = h("div", { class: "profile-note" }, note(about, "accent", "E8FB"), button({ text: t("profile.change"), look: "ghost", click: () => app.show("Play") }));
  return {
    element,
    sync: () => {
      const profile = app.facts.known.playProfile;
      element.hidden = !profile;
      if (!profile) return;
      const card = profile.polaris && profile.picked === "Other" ? "RX 400/500" : profile.picked === "Other" ? t("play.prof.Other").split("\n")[0]! : profile.picked;
      about.textContent = t("profile.about", profile.low ? t("profile.lighter", card) : card);
    },
  };
}
