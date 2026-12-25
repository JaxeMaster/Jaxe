// Release notes as elements. Only these elements, without attributes from the text.
import { h } from "../../dom.ts";
import type { Block, Span } from "./markdown.ts";

const inline = (parts: readonly Span[]) => parts.map(({ text, look }) => (look ? h(look, {}, text) : text));

function table(rows: readonly Span[][][]): HTMLElement {
  const [head = [], ...body] = rows;
  return h(
    "div",
    { class: "updates-table" },
    h("table", {}, h("thead", {}, h("tr", {}, ...head.map((cell) => h("th", {}, ...inline(cell))))), h("tbody", {}, ...body.map((row) => h("tr", {}, ...row.map((cell) => h("td", {}, ...inline(cell))))))),
  );
}

function element(block: Block): HTMLElement {
  switch (block.kind) {
    case "title":
      return h("h2", { class: "updates-title" }, ...inline(block.text));
    case "heading":
      return h("h3", {}, h("span", {}, ...inline(block.text)));
    case "chapter":
      return h("h3", {}, h("span", { class: "updates-mark" }, block.mark), h("span", {}, ...inline(block.text)));
    case "text":
      return h("p", {}, ...inline(block.text));
    case "code":
      return h("pre", {}, block.text);
    case "table":
      return table(block.rows);
    case "item": {
      const item = h("li", {}, h("span", { class: "updates-bullet" }, block.mark ?? "•"), h("span", {}, ...inline(block.text)));
      item.style.setProperty("--depth", String(block.depth));
      return item;
    }
  }
}

export function notesElements(blocks: readonly Block[]): HTMLElement[] {
  const elements: HTMLElement[] = [];
  let list: HTMLElement | undefined;
  for (const block of blocks) {
    const next = element(block);
    if (block.kind !== "item") {
      list = undefined;
      elements.push(next);
      continue;
    }
    if (!list) elements.push((list = h("ul", {})));
    list.append(next);
  }
  return elements;
}
