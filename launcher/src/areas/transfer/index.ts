// Settings, bindings and profiles in and out. The Rust side is src-tauri/src/transfer.
import type { App } from "../../app.ts";
import { say, type Text } from "../../state/i18n.ts";
import type { Area } from "../area.ts";

/** What the backend did, or null when the player closed the question for a file. */
const tell = (app: App, text: Text | null | undefined) => void (text && app.toast(say(text)));

export const area: Area = {
  tools: {
    "Export Bindings": { run: (app) => app.job("transfer.exportBindings") },
    "Import Bindings": { run: (app) => app.job("transfer.importBindings") },
    "Portable Profile": { run: (app) => app.job("transfer.profile") },
    "Export Settings": { run: async (app) => tell(app, await app.run<Text | null>("transfer.export")) },
    "Import Settings": { run: (app) => app.job("transfer.import") },
    "Reset All Settings": { run: (app) => app.job("transfer.reset") },
    "Create Desktop Shortcut": { run: async (app) => tell(app, await app.run<Text | null>("transfer.shortcut")) },
  },
};
