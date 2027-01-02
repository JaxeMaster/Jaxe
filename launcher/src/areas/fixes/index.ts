import { h } from "../../dom.ts";
import { schema } from "../../state/schema.ts";
import type { Area } from "../area.ts";
import { flickerCard } from "./flicker.ts";
import { heapCard } from "./heap.ts";
import { fixList } from "./list.ts";
import { fixCount } from "./texts.ts";

export const area: Area = {
  pages: {
    Fixes: (app) => {
      const parts = [flickerCard(app), heapCard(app), fixList(app, schema.fixes)];
      return {
        element: h("div", { class: "fixes-page" }, ...parts.map((view) => view.element)),
        sync: () => parts.forEach((view) => view.sync()),
      };
    },
  },
  cards: {
    Fixes: (app, cards) => {
      const found = new Set(cards.map(({ id }) => id));
      const fixes = schema.fixes.filter(({ key }) => found.has(`Fixes/${key}`));
      const list = fixes.length ? [fixList(app, fixes, true)] : [];
      const heap = found.has("Fixes/shaderHeap") ? [heapCard(app)] : [];
      const parts = cards[0]?.id === "Fixes/shaderHeap" ? [...heap, ...list] : [...list, ...heap];
      return {
        element: h("div", { class: "fixes-page" }, ...parts.map((view) => view.element)),
        sync: () => parts.forEach((view) => view.sync()),
      };
    },
  },
  badges: { Fixes: (app) => fixCount(app.facts.known.fixes) },
};
