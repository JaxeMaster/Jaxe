// The dialog that downloads the packages, and when it opens by itself. Show-AmdNrDownloadDialog and the end of
// Invoke-RowChanged in release/jaxe.ps1.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { chip, item, itemList } from "../../pages/parts.ts";
import { say, t } from "../../state/i18n.ts";
import type { PackageId } from "./facts.ts";
import { isMissing, isQuick, stillNeeded } from "./rules.ts";

const list: readonly { id: PackageId; name: string; about: string }[] = [
  { id: "suite", name: "neural.pkg.suite", about: "nr.pkg.suite" },
  { id: "mochi", name: "neural.pkg.mochi", about: "nr.pkg.mochi" },
  { id: "xess", name: "neural.pkg.xess", about: "nr.pkg.xess" },
  { id: "launcher", name: "neural.pkg.launcher", about: "nr.pkg.launcher" },
];

let isOpen = false;

/** Downloads a package, or opens AMD-NR Launcher when that is there. Whether it did. */
export const install = (app: App, id: PackageId) => app.job("neural.install", { id });

const isCompiling = (app: App) => app.jobs.now?.name === "shaders.compile";

/** `reason`: why it opens. Not while shaders compile, when nothing can be downloaded. */
export async function openDownloads(app: App, reason: string): Promise<void> {
  if (isOpen) return;
  if (isCompiling(app)) return app.toast(t("ui.compileLater"), "E946");

  let working = false;
  const line = h("span", { attrs: { role: "status" } });
  const amount = h("span", { class: "job-amount" });
  const progress = h("p", { class: "neural-progress" }, line, amount);
  const rows = h("div");
  const body = h("div", { class: "neural-downloads" }, h("p", { class: "neural-reason" }, reason), progress, rows);

  const draw = () => {
    const packages = app.facts.known.neural;
    if (!packages) return;
    const focused = rows.contains(document.activeElement) ? (document.activeElement as HTMLElement).dataset.id : undefined;
    const items = list.map(({ id, name, about }) => {
      const { installed, newest } = packages[id];
      const label = !installed ? t("nr.download") : id === "launcher" ? t("nr.open") : t("nr.reinstall");
      const start = button({ text: label, glyph: installed && id === "launcher" ? undefined : "E896", click: () => void one(id) });
      start.dataset.id = id;
      // Not turned off: that would lose the focus.
      start.setAttribute("aria-disabled", String(working));
      const title = h("span", { class: "neural-name" }, t(name, newest), chip(t(installed ? "nr.installed" : "nr.missing"), installed ? "good" : "warn"));
      return item({ title, text: t(about), end: [start] });
    });
    rows.replaceChildren(itemList(...items));
    body.closest("dialog")?.querySelector(".button.accent")?.setAttribute("aria-disabled", String(working));
    if (focused) rows.querySelector<HTMLElement>(`[data-id="${focused}"]`)?.focus();
  };
  const tell = (text: string) => {
    line.textContent = text;
    amount.textContent = "";
    progress.hidden = !text;
  };

  /** `ids`: what is still to be downloaded, the next one first. */
  async function work(ids: () => PackageId[], act: () => Promise<boolean>, done: string): Promise<void> {
    if (working) return;
    working = true;
    tell(t("nr.dlWait", ids()[0]!));
    draw();
    const is = await act();
    working = false;
    tell(is ? done : t("nr.dlFail", ids().join(", ")));
    draw();
  }
  const missing = () => stillNeeded(app.facts.known.neural);
  const one = (id: PackageId) => work(() => [id], () => install(app, id), t("nr.dlDone", id));
  const all = async () => {
    // One that fails does not keep the others from being installed.
    if (missing().length) await work(missing, () => app.job("neural.needed"), t("nr.dlAllReady"));
    else tell(t("nr.dlAllReady"));
  };

  const stop = [
    app.facts.subscribe((name) => name === "neural" && draw()),
    app.jobs.subscribe(({ type }) => {
      const job = app.jobs.now;
      if (type !== "step" || !working || !job?.step) return;
      const text = say(job.step);
      if (line.textContent !== text) line.textContent = text;
      amount.textContent = job.part === undefined ? "" : `${Math.round(job.part * 100)} %`;
    }),
  ];
  isOpen = true;
  tell("");
  draw();
  void app.run("neural.look");
  await openDialog({
    title: t("nr.dlgTitle"),
    width: 640,
    body,
    buttons: [{ text: t("nr.dlAll"), glyph: "E896", look: "accent", click: () => void all() }, { text: t("ui.close"), first: true }],
  });
  isOpen = false;
  for (const end of stop) end();
}

/** The picks that can need a package. */
const causes = ["AmdNrEnabled", "AmdNrRuntime", "AmdNrFgMode", "FrameGen", "AmdNrQuickNr", "AmdNrOtterRR"];

/** Offers what a new pick needs. */
export function followPicks(app: App, signal: AbortSignal): void {
  const stop = app.settings.subscribe(({ from, keys }) => {
    const packages = app.facts.known.neural;
    // A profile or a reset changes other settings too, and asks nothing.
    if (from !== "user" || !packages || !keys.size || ![...keys].every((key) => causes.includes(key))) return;
    if (isMissing(app.settings.values, packages)) void openDownloads(app, t("neural.needed"));
  });
  signal.addEventListener("abort", stop);
}

let isPrompted = false;

/** Offers the packages of the quick setup when its page opens, once. */
export function promptOnce(app: App): void {
  if (isPrompted || !isQuick(app.settings.values) || app.facts.known.neural?.suite.installed !== false) return;
  if (isCompiling(app)) return;
  isPrompted = true;
  void openDownloads(app, t("neural.noSuiteYet"));
}
