// Placeholder: the tune area has the real card.
import type { App } from "../../app.ts";
import { item } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";

export function tuneCard(_: App): View {
  return { element: item({ glyph: "E916", title: t("play.tune"), text: t("play.tuneNote"), tone: "accent" }), sync: () => {} };
}
