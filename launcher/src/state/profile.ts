// The choice "Profile": the launcher picks the value that suits this PC. What that is now, so that nobody has to guess.
import type { Launch } from "../areas/launch/facts.ts";
import { choiceText, t } from "./i18n.ts";
import type { Row } from "./schema.ts";

export const PROFILE = "Profile";

export interface Stands {
  /** The row's choice it is the same as. Undefined when none is. */
  value: string | undefined;
  /** A word or two, beside "Profile". */
  text: string;
  /** For the help. */
  about: string;
}

export function standsFor({ key, choices }: Row, launch: Launch | undefined): Stands | undefined {
  const own = choices.includes(PROFILE) ? launch?.profile.values[key] : undefined;
  if (own === undefined) return undefined;
  if (own === "console") {
    const { console } = launch!.profile;
    return { value: undefined, text: t("profile.console", console), about: t("profile.isConsole", console) };
  }
  if (own === "monitor") return { value: undefined, text: t("profile.monitor"), about: t("profile.isMonitor") };
  const text = choiceText(key, own);
  return { value: own, text, about: t("profile.is", text) };
}

/** A choice in a line of text: "Profile (medium)". Only a value of the row itself is short enough for it. */
export const choiceWith = (key: string, value: string, stands: Stands | undefined): string =>
  value === PROFILE && stands?.value !== undefined ? `${t("opt.Profile")} (${stands.text})` : choiceText(key, value);
