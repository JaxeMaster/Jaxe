// The choice "Profile": the launcher picks the value that suits this PC. What that is now, so that nobody has to guess.
import type { Launch } from "../areas/launch/facts.ts";
import { choiceText, t } from "./i18n.ts";
import type { Row } from "./schema.ts";

export const PROFILE = "Profile";

export interface Stands {
  /** The row's choice it is the same as. Undefined when none is. */
  value: string | undefined;
  text: string;
}

export function standsFor({ key, choices }: Row, launch: Launch | undefined): Stands | undefined {
  const own = choices.includes(PROFILE) ? launch?.profile[key] : undefined;
  if (own === undefined) return undefined;
  if (own === "game") return { value: undefined, text: t("profile.game") };
  if (choices.includes(own)) return { value: own, text: choiceText(key, own) };
  // The game has more steps of quality than the row.
  return { value: undefined, text: choices.includes("high") ? t("profile.level", own) : own };
}

/** A choice in a line of text: "Profile (medium)". A text is too long for it. */
export const choiceWith = (key: string, value: string, stands: Stands | undefined): string =>
  value === PROFILE && stands?.value ? `${t("opt.Profile")} (${stands.text})` : choiceText(key, value);
