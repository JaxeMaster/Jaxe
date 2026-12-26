// "AMD-NR Packages & Runtimes" on the Neural rendering page: what is installed. Update-AmdNrStatusCard in
// release/jaxe.ps1.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { h } from "../../dom.ts";
import { actionRow, chip, note, panel } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { choiceText, t } from "../../state/i18n.ts";
import { install, openDownloads, promptOnce } from "./downloads.ts";
import type { PackageId, Packages } from "./facts.ts";
import { hasAmdNr, isQuick } from "./rules.ts";

const chips = ({ suite, mochi, xess, launcher }: Packages) =>
  [
    [suite.installed, t("nr.chip.suiteOn", suite.version), t("nr.chip.suiteOff")] as const,
    [mochi.installed, t("nr.chip.mochiOn", mochi.version), t("nr.chip.mochiOff")] as const,
    [xess.installed, t("nr.chip.xessOn"), t("nr.chip.xessOff")] as const,
    [launcher.installed, t("nr.chip.lchOn"), t("nr.chip.lchOff")] as const,
  ].map(([is, on, off]) => chip(is ? on.replace("  ", " ") : off, is ? "good" : "warn"));

function labels({ suite, mochi, xess, launcher }: Packages): Record<Exclude<PackageId, "anr">, string> {
  const old = suite.installed && suite.version && suite.version !== suite.newest;
  return {
    suite: suite.installed ? t("nr.btn.suiteOn") + (old ? ` (${suite.newest})` : "") : t("nr.btn.suiteOff"),
    mochi: mochi.installed ? t("nr.btn.mochiOn") : t("nr.btn.mochiOff"),
    xess: xess.installed ? t("nr.btn.xessOn") : t("nr.btn.xessOff"),
    launcher: launcher.installed ? t("nr.btn.lchOn") : t("nr.btn.lchOff"),
  };
}

export function packagesCard(app: App): View {
  const state = h("div", { class: "neural-chips" });
  const buttons = (["suite", "mochi", "xess", "launcher"] as const).map((id) => {
    const element = button({ text: " ", glyph: "E896", look: id === "launcher" ? "ghost" : "normal", click: () => void install(app, id) });
    return { id, element, label: element.querySelector("span:last-child")! };
  });
  const missing = button({ text: t("nr.dlMissing"), glyph: "E896", look: "accent", click: () => void openDownloads(app, t("nr.dlgSub")) });
  const folder = button({ text: t("nr.openDir"), glyph: "E8B7", look: "ghost", click: () => void app.run("neural.folder") });
  const head = h("div", { class: "neural-head" }, h("p", {}, t("nr.cardSub")), missing);
  const element = panel(t("nr.cardTitle"), h("div", { class: "neural-card" }, head, state, actionRow(...buttons.map((one) => one.element), folder)));
  let drawn: Packages | undefined;
  let isNew = true;

  void app.run("neural.look");
  return {
    element,
    sync() {
      element.hidden = !hasAmdNr(app.settings.values);
      const packages = app.facts.known.neural;
      if (!packages) return;
      if (isNew) promptOnce(app);
      isNew = false;
      if (packages === drawn) return;
      drawn = packages;
      state.replaceChildren(...chips(packages));
      const texts = labels(packages);
      for (const { id, label } of buttons) label.textContent = texts[id];
    },
  };
}

/** Where to go to change what the preset has set. */
export function managedHint(app: App): View {
  const element = h("div", { class: "section" }, note(t("nr.managed", choiceText("AmdNrQuickPreset", "Custom"))));
  return { element, sync: () => void (element.hidden = !isQuick(app.settings.values)) };
}
