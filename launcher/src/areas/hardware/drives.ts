// The drives a page file can go on, as the backend lists them.
import { t } from "../../state/i18n.ts";

export interface Drive {
  id: string;
  /** "C: (Windows)" */
  name: string;
  freeGb: number;
  windows: boolean;
}

/** "D: Games  -  1,204 GB free". The number's place in the text has a format of .NET. */
export const driveText = ({ name, freeGb }: Drive): string => t("page.free").replace(/\{([01])[^}]*\}/g, (_, n) => (n === "0" ? name : freeGb.toLocaleString()));
