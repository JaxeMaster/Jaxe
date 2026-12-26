// The profile: a card for each series of graphics cards, and a remark when it means lighter detail.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { h, newId } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { chip, note } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type { Values } from "../../state/values.ts";
import type { Series } from "./facts.ts";
import { done } from "./reply.ts";
import { cardText } from "./texts.ts";

const cards: { series: Series; text: string }[] = [
  { series: "RX 9000", text: "play.prof.RX 9000" },
  { series: "RX 7000", text: "play.prof.RX 7000" },
  { series: "RX 6000", text: "play.prof.RX 6000" },
  { series: "Other", text: "play.prof.Other" },
];

/** The settings of the button for cards with little memory. */
export function smallCardChanges({ FrameRate }: Values): Record<string, string> {
  return { Console: "Series S", FrameGen: "Off", AmdNrFgMode: "Off", ...(FrameRate === "30 game, 60 shown" && { FrameRate: "30" }) };
}

function profileCard(app: App, card: (typeof cards)[number]): View {
  const { series } = card;
  const name = h("span", { class: "play-profile-name" });
  const about = h("span", { class: "play-profile-about" });
  const own = chip(t("ui.yourCard"), "accent");
  const element = h(
    "button",
    {
      class: "card play-profile",
      attrs: { type: "button", "aria-pressed": "false" },
      onclick: async () => {
        // Picking resets settings; the picked one only says that it is.
        if (app.facts.known.playProfile?.picked === series) return;
        if (await done(app.run("play.profile", { series }))) app.toast(t("ui.profPicked", name.textContent));
      },
    },
    h("span", { class: "play-profile-head" }, name, own, h("span", { class: "play-profile-mark" }, icon("E73E", 12))),
    about,
  );
  return {
    element,
    sync: () => {
      const profile = app.facts.known.playProfile;
      [name.textContent, about.textContent] = cardText(card, profile);
      element.setAttribute("aria-pressed", String(profile?.picked === series));
      own.hidden = profile?.own !== series;
      element.disabled = !app.settings.editable || !profile;
    },
  };
}

export function profileSection(app: App): View {
  const label = newId("profile");
  const views = cards.map((card) => profileCard(app, card));
  const remark = h("span");
  const small = button({ text: t("ui.seriesSNoFg"), click: () => app.edit(smallCardChanges(app.settings.values)) });
  const low = h("div", { class: "card panel play-low" }, note(remark), small);
  return {
    element: h(
      "section",
      { class: "section" },
      h("div", { class: "play-head" }, h("h2", { class: "eyebrow", attrs: { id: label } }, t("play.profile")), h("p", {}, t("ui.profileReset"))),
      h("div", { class: "play-profiles", attrs: { role: "group", "aria-labelledby": label } }, ...views.map((view) => view.element)),
      low,
    ),
    sync: () => {
      for (const view of views) view.sync();
      const profile = app.facts.known.playProfile;
      low.hidden = !profile?.low;
      if (!profile?.low) return;
      remark.textContent = t(profile.small ? "ui.smallCard" : "ui.profLowNote");
      const { values, editable } = app.settings;
      small.hidden = !profile.small || Object.entries(smallCardChanges(values)).every(([key, value]) => values[key] === value);
      small.disabled = !editable;
    },
  };
}
