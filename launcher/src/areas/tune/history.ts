// The benchmarks that ran on this install: a list that is only read, one run's report with a chart of its frame times,
// and two runs side by side with what differs between them. The backend lists the folders; the window has names and an
// id. The parts of the dialog and the chart's crosshair come from the launcher of vicity (GPL-3.0-or-later),
// `benchHistory` in launcher/src/main.ts.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { note } from "../../pages/parts.ts";
import { t } from "../../state/i18n.ts";
import { delta, differences, type Frame, frameAt, isWhole, path, plot, rivals, type Second, step, ticks, uncompared } from "./chart.ts";
import { copyReport, reportView, stateChip } from "./report.ts";
import { amount, madeText, type Report, type Run } from "./runs.ts";

interface History {
  /** Newest first. */
  runs: Run[];
  /** How many there are; the window gets the newest ones. */
  total: number;
}

/** The chart's box in the units of its drawing. It is stretched to the room there is. */
const WIDTH = 700;
const HEIGHT = 170;

const SVG = "http://www.w3.org/2000/svg";

/** One run's frame times over the lap, with a crosshair that names the frame under it. */
export function frameChart(rows: readonly Second[]): HTMLElement {
  const drawn = plot(rows);
  const marks = ticks(drawn.max);
  const top = marks.at(-1)!;
  const seconds = drawn.duration / 1000;
  const every = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600].find((n) => seconds / n <= 7) ?? seconds;
  const along = Array.from({ length: Math.floor(seconds / every) + 1 }, (_, n) => n * every);
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", `0 0 ${WIDTH} ${HEIGHT}`);
  svg.setAttribute("preserveAspectRatio", "none");
  svg.setAttribute("aria-hidden", "true");
  const line = document.createElementNS(SVG, "path");
  line.setAttribute("d", path(drawn, top, WIDTH, HEIGHT));
  svg.append(line);
  const cross = h("i", { class: "tune-chart-cross" });
  const dot = h("i", { class: "tune-chart-dot" });
  const read = h("output", { class: "tune-chart-read" });
  cross.hidden = dot.hidden = true;
  let at: number | undefined;
  const show = (t0: number, frame: Frame | undefined) => {
    const x = `${((frame?.t ?? t0) / drawn.duration) * 100}%`;
    cross.hidden = false;
    cross.style.left = x;
    dot.hidden = !frame;
    if (frame) {
      dot.style.left = x;
      dot.style.bottom = `${(Math.min(frame.ms, top) / top) * 100}%`;
    }
    const second = amount((frame?.t ?? t0) / 1000, 2);
    read.textContent = frame ? t("tune.history.read", second, amount(frame.ms)) : t("tune.history.readGap", second);
  };
  const hide = () => {
    cross.hidden = dot.hidden = true;
    read.textContent = "";
    at = undefined;
  };
  const box = h(
    "div",
    {
      class: "tune-chart-plot",
      attrs: { tabindex: 0, role: "img", "aria-label": t("tune.history.chartKeys") },
      onpointermove: (event) => {
        const { left, width } = box.getBoundingClientRect();
        const t0 = Math.max(0, Math.min(1, (event.clientX - left) / width)) * drawn.duration;
        const frame = frameAt(drawn, t0);
        at = frame?.t ?? t0;
        show(t0, frame);
      },
      onpointerleave: hide,
      onblur: hide,
      onkeydown: (event) => {
        if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
        event.preventDefault();
        const frame = step(drawn, at, event.key === "ArrowRight" ? 1 : -1);
        if (!frame) return;
        at = frame.t;
        show(frame.t, frame);
      },
    },
    ...marks.map((mark) => {
      const grid = h("i", { class: "tune-chart-grid" }, h("span", {}, String(mark)));
      grid.style.bottom = `${(mark / top) * 100}%`;
      return grid;
    }),
    svg,
    cross,
    dot,
  );
  const axis = h(
    "div",
    { class: "tune-chart-axis", attrs: { "aria-hidden": "true" } },
    ...along.map((second) => {
      const mark = h("span", {}, String(second));
      mark.style.left = `${(second / seconds) * 100}%`;
      return mark;
    }),
  );
  return h("div", { class: "tune-chart" }, h("div", { class: "tune-chart-head" }, h("b", {}, t("tune.history.chart")), read), box, axis, h("p", { class: "tune-chart-note" }, t("tune.history.chartNote")));
}

const names: Record<string, string> = { build: "tune.history.build", pc: "tune.history.pc", driver: "tune.history.driver" };

/** Two runs side by side: the main figures of both with the difference, and what else is not the same. */
export function compareView(run: Run, base: Run): HTMLElement {
  const [a, b] = [run.figures!, base.figures!];
  const fps = (value: number) => t("tune.report.fps", amount(value));
  const ms = (value: number) => t("tune.report.ms", amount(value));
  const rows: [name: string, a: number, b: number, write: (value: number) => string][] = [
    [t("tune.report.average"), a.fpsAverage, b.fpsAverage, fps],
    [t("tune.report.low1"), a.low1, b.low1, fps],
    [t("tune.report.low01"), a.low01, b.low01, fps],
    ["P99", a.msP99, b.msP99, ms],
    [t("tune.report.longest"), a.msLongest, b.msLongest, ms],
  ];
  const signed = (value: number) => (value > 0 ? "+" : value < 0 ? "\u2212" : "\u00b1") + amount(Math.abs(value));
  const cell = (tag: "th" | "td", text: string, scope?: string) => h(tag, { attrs: { scope } }, text);
  const differs = differences(run, base).map((name) => (names[name] ? t(names[name]) : name));
  const unknown = uncompared(run, base);
  return h(
    "div",
    { class: "tune-compare" },
    h(
      "table",
      {},
      h("thead", {}, h("tr", {}, cell("th", ""), cell("th", madeText(run.id), "col"), cell("th", madeText(base.id), "col"), cell("th", t("tune.history.difference"), "col"))),
      h("tbody", {}, ...rows.map(([name, own, other, write]) => h("tr", {}, cell("th", name, "row"), cell("td", write(own)), cell("td", write(other)), cell("td", signed(delta(own, other)))))),
    ),
    note(differs.length > 0 ? t("tune.history.differs", differs.join(", ")) : t(isWhole(run, base) ? "tune.history.same" : "tune.history.sameKnown")),
    unknown.length > 0 && note(t("tune.history.withheld", unknown.join(", "))),
    note(t("tune.history.single")),
  );
}

/** Why nothing stands beside this run, or nothing when something can. */
function alone(run: Run, others: readonly Run[]): string | undefined {
  if (run.state === "rejected") return t("tune.history.notRejected");
  if (run.state === "summary") return t("tune.history.notSummary");
  return others.length === 0 ? t("tune.history.alone") : undefined;
}

/** The line under a run's time in the list: its main figures, or what its summary begins with. */
function lineOf({ figures, summary }: Run): string {
  if (figures) return t("tune.history.line", amount(figures.fpsAverage), amount(figures.low1));
  return summary.find((line) => line.startsWith("avg ")) ?? summary[0] ?? "";
}

export async function showHistory(app: App): Promise<void> {
  const history = await app.run<History>("tune.history", {});
  if (!history) return;
  if (history.runs.length === 0) return app.toast(t("tune.history.empty"), "E946");
  const { runs } = history;
  let picked = runs[0]!;
  let base: Run | undefined;
  /** `null` for a run whose frames could not be read. */
  const frames = new Map<string, Second[] | null>();
  const texts = new Map<string, string>();
  const detail = h("div", { class: "tune-history-detail", attrs: { tabindex: -1 } });
  const list = h("div", { class: "tune-history-list", attrs: { role: "group", "aria-label": t("tune.history.runs") } });

  /** The chart of a run, or the place its chart comes to, or why it has none. */
  const chartOf = (run: Run): HTMLElement | false => {
    if (!run.hasFrames) return run.state !== "summary" && note(t("tune.history.noFrames"));
    const rows = frames.get(run.id);
    if (rows === null) return note(t("tune.history.framesFailed"), "warn");
    return rows ? frameChart(rows) : h("div", { class: "tune-chart-wait" });
  };
  const draw = () => {
    const others = rivals(picked, runs);
    if (base && !others.includes(base)) base = undefined;
    const why = alone(picked, others);
    detail.replaceChildren(reportView(picked, base ? compareView(picked, base) : why !== undefined && note(why), chartOf(picked)));
    list.replaceChildren(
      ...runs.map((run) => {
        const pick = h(
          "button",
          { class: "tune-history-run", attrs: { type: "button", "aria-pressed": String(run === picked) }, onclick: () => choose(run) },
          h("span", { class: "tune-history-when" }, h("b", {}, madeText(run.id)), stateChip(run)),
          h("span", { class: "tune-history-line" }, lineOf(run)),
        );
        const beside = others.includes(run) && button({ text: t(run === base ? "tune.history.compared" : "tune.history.compare"), look: "ghost", class: "tune-history-beside", tip: t("tune.history.compareTip", madeText(picked.id), madeText(run.id)), click: () => compare(run) });
        if (beside) beside.setAttribute("aria-pressed", String(run === base));
        return h("div", { class: "tune-history-item" }, pick, beside);
      }),
    );
  };
  const compare = (run: Run) => {
    base = run === base ? undefined : run;
    draw();
    list.querySelector<HTMLElement>(`.tune-history-item:nth-child(${runs.indexOf(run) + 1}) .tune-history-beside`)?.focus();
  };
  const choose = (run: Run) => {
    picked = run;
    // One that could not be read is asked for again.
    if (frames.get(run.id) === null) frames.delete(run.id);
    draw();
    list.querySelector<HTMLElement>('[aria-pressed="true"].tune-history-run')?.focus();
    detail.scrollTop = 0;
    void load(run);
  };
  const load = async (run: Run) => {
    if (!run.hasFrames || frames.has(run.id)) return;
    // Without an answer the backend said why.
    const rows = (await app.run<Second[]>("tune.frames", { id: run.id })) ?? null;
    frames.set(run.id, rows);
    // Only the chart: the list keeps its focus, and what was opened and scrolled to stays.
    const chart = chartOf(run);
    if (picked === run && chart) detail.querySelector(".tune-chart-wait")?.replaceWith(chart);
  };
  const copy = async () => {
    const { id } = picked;
    const text = texts.get(id) ?? (await app.run<Report>("tune.report", { id }))?.text;
    if (text === undefined) return;
    texts.set(id, text);
    await copyReport(app, text);
  };

  draw();
  void load(picked);
  const more = history.total > runs.length && h("p", { class: "tune-history-more" }, t("tune.history.newest", runs.length, history.total));
  await openDialog({
    title: t("tune.history.title"),
    width: 1000,
    height: 700,
    body: h("div", { class: "tune-history" }, h("div", { class: "tune-history-side" }, list, more), detail),
    buttons: [{ text: t("tune.report.copy"), glyph: "E8C8", click: () => void copy() }, { text: t("ui.close"), first: true }],
  });
}

/** The button above the tools that opens the history. */
export const historyButton = (app: App): HTMLElement => button({ text: t("tune.history.title"), glyph: "E81C", click: () => void showHistory(app) });
