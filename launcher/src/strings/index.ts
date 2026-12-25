// Texts the PowerShell launcher does not have, so there is no translation to take over. Everything else comes from
// src/locales, which `pnpm sync` makes from that launcher. One file for each area; the Rust side reads the same files.
import addons from "./addons.json" with { type: "json" };
import app from "./app.json" with { type: "json" };
import controls from "./controls.json" with { type: "json" };
import fixes from "./fixes.json" with { type: "json" };
import hardware from "./hardware.json" with { type: "json" };
import launch from "./launch.json" with { type: "json" };
import mcp from "./mcp.json" with { type: "json" };
import neural from "./neural.json" with { type: "json" };
import play from "./play.json" with { type: "json" };
import reports from "./reports.json" with { type: "json" };
import saves from "./saves.json" with { type: "json" };
import shaders from "./shaders.json" with { type: "json" };
import start from "./start.json" with { type: "json" };
import themes from "./themes.json" with { type: "json" };
import transfer from "./transfer.json" with { type: "json" };
import tune from "./tune.json" with { type: "json" };
import updates from "./updates.json" with { type: "json" };

export const strings: Readonly<Record<string, string>> = {
  ...app,
  ...hardware,
  ...launch,
  ...start,
  ...play,
  ...fixes,
  ...addons,
  ...neural,
  ...saves,
  ...shaders,
  ...transfer,
  ...controls,
  ...updates,
  ...tune,
  ...reports,
  ...themes,
  ...mcp,
};
