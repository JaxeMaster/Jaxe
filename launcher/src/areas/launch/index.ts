import { t } from "../../state/i18n.ts";
import type { Area } from "../area.ts";
import { profileNote } from "./note.ts";

export const area: Area = {
  above: { Graphics: [profileNote], Detail: [profileNote] },
  tools: {
    "Copy Launch Info": {
      run: async (app) => {
        const text = await app.run<string>("launch.info");
        if (text === undefined) return;
        try {
          await navigator.clipboard.writeText(text);
          app.toast(t("msg.launchInfoCopied"), "E8C8");
        } catch (error) {
          app.toast(t("launch.copyFailed", error instanceof Error ? error.message : String(error)), "E7BA");
        }
      },
    },
  },
};
