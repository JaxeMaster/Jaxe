// A benchmark's report in the window: its figures, why it is not compared with others when it is not, and a button
// that copies it as text. Which parts a report has comes from the launcher of vicity (GPL-3.0-or-later), `showBench`
// in launcher/src/main.ts.
import type { App } from "../../app.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { chip, factList, note } from "../../pages/parts.ts";
import { t } from "../../state/i18n.ts";
import { figureRows, knownFacts, madeText, reasonText, type Report, type Run } from "./runs.ts";

const states = { comparable: "tune.report.comparable", rejected: "tune.report.rejected", summary: "tune.report.summary" } as const;

export function stateChip({ state }: Run): HTMLElement {
  return chip(t(states[state]), state === "comparable" ? "good" : state === "rejected" ? "bad" : "plain");
}

/** Names with values under each other, closed until they are asked for. */
function more(title: string, lines: readonly string[]): HTMLElement | false {
  if (lines.length === 0) return false;
  return h("details", { class: "tune-more" }, h("summary", {}, title), h("ul", {}, ...lines.map((line) => h("li", {}, line))));
}

/** All that is known of one run. `extra` goes between the figures and the rest. */
export function reportView(run: Run, ...extra: (HTMLElement | false)[]): HTMLElement {
  const figures = run.figures
    ? figureRows(run.figures).map(({ group, cells }) =>
        h("div", { class: "tune-figures", attrs: { role: "group", "aria-label": group } }, h("div", { class: "tune-group" }, group), ...cells.map(([name, value]) => h("div", { class: "tune-figure" }, h("span", {}, name), h("b", {}, value)))),
      )
    : [run.state !== "summary" && note(t("tune.report.noFigures"), "warn")];
  return h(
    "div",
    { class: "tune-report" },
    h("div", { class: "tune-report-head" }, h("b", {}, madeText(run.id)), stateChip(run)),
    run.reasons.length > 0 && h("div", { class: "tune-why" }, note(t("tune.report.why"), "bad"), h("ul", {}, ...run.reasons.map((code) => h("li", {}, reasonText(code))))),
    run.state === "summary" && note(t("tune.report.summaryNote")),
    ...figures,
    run.figures !== null && run.cap !== null && note(t("tune.report.cap", run.cap)),
    run.figures !== null && note(t("tune.report.lowNote")),
    ...extra,
    factList(knownFacts(run)),
    more(
      t("tune.report.settings"),
      [run.settings, run.switches].flatMap((pairs) => Object.entries(pairs).map(([key, value]) => `${key} = ${value}`)),
    ),
    more(t("tune.report.result"), run.summary),
  );
}

/** Puts a report on the clipboard as text, and says whether it is there. */
export async function copyReport(app: App, text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    app.toast(t("tune.report.copied"), "E8C8");
  } catch (error) {
    app.toast(t("launch.copyFailed", error instanceof Error ? error.message : String(error)), "E7BA");
  }
}

/**
 * Shows the report of a run by its id. Nothing opens when the backend has none; it said so. `history` opens the other
 * runs in its place. `notes` are said above it.
 */
export async function showReport(app: App, id: string, history: (app: App) => unknown, notes: readonly string[] = []): Promise<void> {
  const report = await app.run<Report>("tune.report", { id });
  if (!report) return;
  const answer = await openDialog({
    title: t("tune.report.title"),
    width: 720,
    body: h("div", { class: "tune-report-body" }, ...notes.map((line) => note(line)), reportView(report)),
    buttons: [{ text: t("tune.history.title"), glyph: "E81C" }, { text: t("tune.report.copy"), glyph: "E8C8", click: () => void copyReport(app, report.text) }, { text: t("ui.close"), first: true }],
  });
  if (answer === 0) await history(app);
}
