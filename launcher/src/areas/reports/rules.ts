import { t } from "../../state/i18n.ts";
import type { Jobs } from "../../state/jobs.ts";
import type { Tester } from "./facts.ts";

/** The most characters of a feedback. Shorter than the least says nothing. The backend refuses others. */
export const longest = 1500;
export const shortest = 10;

/** What the player wrote, without what no keyboard types but a paste can bring. */
// eslint-disable-next-line no-control-regex
export const clean = (text: string): string => text.replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/g, "").trim();

/** Why this feedback cannot go yet. */
export function problem(text: string, busy: boolean): string | undefined {
  if (clean(text).length < shortest) return t("fb.short");
  return busy ? t("app.busy") : undefined;
}

/** Whether somebody is logged in, and who. */
export function loginText(tester: Tester | undefined): string {
  if (tester?.loggedIn) return tester.name ? t("reports.loggedInAs", tester.name) : t("reports.loggedInNoName");
  return t(tester?.earlier ? "reports.earlierKey" : "reports.loggedOut");
}

/** Stops this job, also when it is only about to begin. What it returns ends the wait for that. */
export function giveUp(name: string, jobs: Pick<Jobs, "now" | "subscribe">, cancel: () => void): () => void {
  if (jobs.now?.name === name) cancel();
  return jobs.subscribe((news) => {
    if (news.type === "started" && news.name === name) cancel();
  });
}
