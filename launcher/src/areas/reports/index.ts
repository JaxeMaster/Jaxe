// Reports: saving and opening the logs, feedback, and the login of testers. The questions after a crash come from the
// backend's job `reports.crash`.
import type { App } from "../../app.ts";
import { type DialogButton, openDialog } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { chip } from "../../pages/parts.ts";
import { t } from "../../state/i18n.ts";
import type { Area } from "../area.ts";
import "./facts.ts";
import { clean, giveUp, loginText, longest, problem } from "./rules.ts";

/** What was written and not sent, for the next time the dialog opens. */
let unsent = "";

/** `Show-FeedbackDialog`. */
async function writeFeedback(app: App): Promise<void> {
  const words = h("textarea", { class: "text reports-words", attrs: { maxlength: longest, "aria-label": t("fb.title"), autofocus: "" } });
  words.value = unsent;
  const logs = h("input", { attrs: { type: "checkbox" } });
  logs.checked = true;
  const state = h("p", { class: "reports-state", attrs: { role: "status" } });
  const body = h(
    "div",
    { class: "reports-form" },
    h("p", { class: "reports-note" }, t("fb.note")),
    words,
    h("label", { class: "check" }, logs, h("span", { class: "check-box" }, icon("E73E", 14)), h("span", {}, t("fb.logs"))),
    state,
  );
  const sent = new AbortController();
  let sending = false;
  let settle = () => {};
  const send = async () => {
    if (sending) return;
    const why = problem(words.value, !!app.jobs.now);
    state.textContent = why ?? t("reports.sendingFeedback");
    state.classList.toggle("bad", !!why);
    if (why) return words.focus();
    const button = body.closest("dialog")!.querySelector<HTMLButtonElement>(".dialog-foot .accent")!;
    const enable = (on: boolean) => {
      sending = !on;
      words.readOnly = !on;
      logs.disabled = button.disabled = !on;
    };
    const text = words.value;
    enable(false);
    // Not on the button any more, which is off now.
    words.focus();
    const done = await app.job("reports.feedback", { text: clean(text), logs: logs.checked });
    settle();
    enable(true);
    state.textContent = "";
    if (!done) return;
    // The dialog may be closed already, and another one have newer words.
    if (unsent === text) unsent = "";
    words.value = "";
    sent.abort();
  };
  await openDialog({
    title: t("fb.title"),
    width: 600,
    body,
    signal: sent.signal,
    buttons: [{ text: t("fb.cancel") }, { text: t("fb.send"), look: "accent", click: () => void send() }],
  });
  unsent = words.value;
  // Closed in any way, also by Esc: the report must not go out behind the player's back.
  if (sending) settle = giveUp("reports.feedback", app.jobs, app.cancel);
}

/** `Show-TesterLoginDialog`. The login goes on in the browser, and the dock shows the wait. */
async function testerLogin(app: App): Promise<void> {
  const { tester } = app.facts.known;
  const loggedIn = !!tester?.loggedIn;
  const known = loggedIn || !!tester?.earlier;
  const body = h("div", { class: "reports-form" }, h("p", { class: "reports-note" }, t("reports.testerNote")), h("div", {}, chip(loginText(tester), known ? "good" : "plain")));
  const buttons: (DialogButton & { job?: string })[] = [{ text: t("ui.close") }];
  if (known) buttons.unshift({ text: t(loggedIn ? "reports.logOut" : "reports.removeKey"), glyph: "E711", job: "reports.logout" });
  if (!loggedIn) buttons.push({ text: t("reports.logIn"), glyph: "fluxer", look: "accent", first: true, job: "reports.login" });
  const job = buttons[await openDialog({ title: t("reports.testerTitle"), width: 540, body, buttons })]?.job;
  if (job) await app.job(job);
}

export const area: Area = {
  tools: {
    "Save Logs": { run: (app) => app.job("reports.save") },
    "Open Logs": { run: (app) => app.run("reports.open") },
    "Send Feedback": { run: writeFeedback },
    "Tester Key": { run: testerLogin },
  },
};
