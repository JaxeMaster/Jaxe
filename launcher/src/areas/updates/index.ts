import type { Area } from "../area.ts";
import { changelogPage } from "./changelog.ts";
import "./facts.ts";
import { openVersions } from "./versions.ts";

export const area: Area = {
  pages: { Changelog: changelogPage },
  tools: {
    "Switch Version": { run: openVersions },
    "Check Updates": { run: (app) => app.job("updates.check") },
  },
};
