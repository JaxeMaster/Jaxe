// What the window shows of a job: its progress in the dock, its questions as dialogs, and how it ended.
import type { App } from "../app.ts";
import type { Bridge, JobNews, Question } from "../bridge/index.ts";
import { button } from "../controls/button.ts";
import { openDialog } from "../controls/dialog.ts";
import { h } from "../dom.ts";
import { setTip } from "../controls/tooltip.ts";
import { icon } from "../icons/index.ts";
import { say, t, type Text } from "../state/i18n.ts";

const glyphs = { info: "E946", question: "E9CE", warning: "E7BA", error: "EA39" } as const;

/** A message of the backend's. Resolves with the button, -1 when it was closed without one. */
export function showQuestion(question: Question, signal?: AbortSignal): Promise<number> {
  const { kind, lines, buttons } = question;
  if (kind === "listing") return showListing(question, signal);
  const text = lines.flatMap((line) => say(line).split("\n")).filter((line) => line.trim());
  return openDialog({
    title: "jaxe",
    width: 560,
    signal,
    body: h("div", { class: `question ${kind}` }, h("span", { class: "question-icon" }, icon(glyphs[kind], 22)), h("div", {}, ...text.map((line) => h("p", {}, line)))),
    buttons: buttons.map((label, i) => ({ text: say(label), look: i === 0 ? "accent" : "normal", first: i === 0 })),
  });
}

function showListing({ lines: [title, ...lines], buttons }: Question, signal?: AbortSignal): Promise<number> {
  const name = title ? say(title) : "jaxe";
  const text = h("textarea", { class: "listing", attrs: { readonly: true, wrap: "off", spellcheck: "false", "aria-label": name } });
  text.value = lines.map(say).join("\n");
  return openDialog({
    title: name,
    width: 790,
    height: 610,
    signal,
    body: text,
    buttons: buttons.map((label, i) => ({ text: say(label), look: i === 0 ? "accent" : "normal", first: i === 0 })),
  });
}

/** Tells why something did not work. */
export function showFailure(lines: readonly Text[]): void {
  const told = lines.length ? [...lines] : [{ key: "app.actionFailed", args: [] }];
  void showQuestion({ kind: "error", lines: told, buttons: [{ key: "app.ok", args: [] }] });
}

export function jobPanel(app: App, bridge: Bridge, signal: AbortSignal) {
  const text = h("span", { class: "job-text" });
  const amount = h("span", { class: "job-amount" });
  const fill = h("span");
  const bar = h("div", { class: "job-bar", attrs: { role: "progressbar", "aria-valuemin": 0, "aria-valuemax": 100 } }, fill);
  const cancel = button({ text: t("tk.cancel"), glyph: "E711", click: () => bridge.cancel() });
  const element = h("div", { class: "job", attrs: { role: "status" } }, h("div", { class: "job-line" }, text, amount), bar, cancel);
  let asking: { id: number; stop: AbortController } | undefined;

  const draw = () => {
    const job = app.jobs.now;
    element.hidden = !job;
    if (!job) return;
    text.textContent = job.step ? say(job.step) : t("app.working");
    // A step of Tune names its number, what it is doing and its settings, which is more than the dock has room for.
    setTip(text, text.scrollWidth > text.clientWidth ? text.textContent : undefined);
    const known = job.part !== undefined;
    amount.textContent = known ? `${Math.round(job.part! * 100)} %` : "";
    bar.classList.toggle("unknown", !known);
    fill.style.width = known ? `${job.part! * 100}%` : "";
    if (known) bar.setAttribute("aria-valuenow", String(Math.round(job.part! * 100)));
    else bar.removeAttribute("aria-valuenow");
    bar.setAttribute("aria-label", text.textContent);
  };

  const ask = async (id: number, number: number, question: Question) => {
    asking?.stop.abort();
    const own = new AbortController();
    asking = { id, stop: own };
    const answer = await showQuestion(question, own.signal);
    if (own.signal.aborted) return;
    app.jobs.answered(number);
    bridge.answer(id, number, answer < 0 ? null : answer);
  };

  const hear = (news: JobNews) => {
    draw();
    if (news.type === "question") void ask(news.id, news.number, news.question);
    else if (news.type === "toast") app.toast(say(news.text), news.glyph);
    else if (news.type === "ended") {
      if (asking?.id === news.id) asking.stop.abort();
      if (news.outcome === "failed") showFailure(news.lines);
      else if (news.text) app.toast(say(news.text));
    }
  };
  signal.addEventListener("abort", app.jobs.subscribe(hear));
  draw();
  // After the window is complete, which shows the messages.
  queueMicrotask(() => app.jobs.unheard().forEach(hear));
  // The window was built again in another language while a question was open.
  const open = app.jobs.now;
  if (open?.question) void ask(open.id, open.question.number, open.question.question);
  signal.addEventListener("abort", () => asking?.stop.abort());
  return element;
}
