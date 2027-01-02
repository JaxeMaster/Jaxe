// New-RebarDialog: what the GPU check found, what it means, and where to go from there.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { item, note } from "../../pages/parts.ts";
import { say, t } from "../../state/i18n.ts";
import type { Rebar } from "./facts.ts";

/** The colour and the sign of a result; without one the check still runs. */
export function looks(rebar: Rebar | undefined): { tone: "good" | "warn" | "accent"; sign: string } {
  if (rebar?.tone === "good") return { tone: "good", sign: "E73E" };
  if (rebar?.tone === "warn") return { tone: "warn", sign: "E7BA" };
  return { tone: "accent", sign: "E946" };
}

export const readings = ({ tip }: Rebar): string[] => tip.map(say);

export async function openRebar(app: App, rebar: Rebar): Promise<void> {
  const done = new AbortController();
  const open = (id: "guide" | "drivers" | "requirements") => void app.run("hardware.open", id);
  const line = (text: string) => h("p", {}, text);

  const copy = button({
    text: t("hardware.copy"),
    glyph: "E8C8",
    tip: t("hardware.copyTip"),
    click: async () => {
      try {
        await navigator.clipboard.writeText([say(rebar.label), ...readings(rebar)].join("\r\n"));
        copy.querySelector("span")!.textContent = t("hardware.copied");
      } catch {
        app.toast(t("hardware.copyFailed"), "E7BA");
      }
    },
  });
  const retry = button({
    text: t("ui.btn.Retry"),
    glyph: "E72C",
    click: () => {
      done.abort();
      void app.run("hardware.probe");
    },
  });
  const { tone, sign } = looks(rebar);
  const body = h(
    "div",
    { class: "hardware-dialog" },
    item({ glyph: sign, title: say(rebar.label), text: say(rebar.meaning), tone, end: [["unknown", "likely"].includes(rebar.state) && retry] }),
    rebar.firmware && note(say(rebar.firmware)),
    h("div", { class: "hardware-readings" }, h("div", {}, ...readings(rebar).map(line)), copy),
    rebar.hasDrivers &&
      h(
        "div",
        { class: "item" },
        h("p", { class: `item-text ${rebar.oldDriver ? "hardware-warn" : "quiet"}` }, t(rebar.oldDriver ? "hardware.driverOld" : "hardware.driverOffline")),
        button({ text: t("hardware.drivers"), glyph: "E71B", click: () => open("drivers") }),
      ),
    h("h3", { class: rebar.uploadsWarn ? "hardware-warn" : "" }, say(rebar.uploads)),
    line(say(rebar.action)),
    h("h3", {}, t("hardware.about")),
    h("p", { class: "quiet" }, t("hardware.aboutRebar")),
    h("p", { class: "quiet" }, t("hardware.aboutUploads")),
  );
  await openDialog({
    title: t("hardware.title"),
    width: 620,
    body,
    signal: done.signal,
    buttons: [
      { text: say(rebar.guide), glyph: "E71B", click: () => open("guide") },
      { text: t("hardware.requirements"), glyph: "E71B", click: () => open("requirements") },
      { text: t("ui.close"), look: "accent", first: true },
    ],
  });
}
