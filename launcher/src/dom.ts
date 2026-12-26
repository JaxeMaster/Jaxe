// Building elements without a framework. Text always goes in as text, never as markup.

type Child = Node | string | false | null | undefined;
type Handlers = { [K in keyof HTMLElementEventMap as `on${K}`]?: (event: HTMLElementEventMap[K]) => void };
type Properties = Handlers & {
  class?: string;
  /** Attributes; false and undefined are left out, true is an empty one. */
  attrs?: Record<string, string | number | boolean | undefined>;
};

export function h<K extends keyof HTMLElementTagNameMap>(tag: K, properties: Properties = {}, ...children: Child[]): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(properties)) {
    if (name === "class") element.className = value as string;
    else if (name === "attrs") setAttributes(element, value as Properties["attrs"] & object);
    else element.addEventListener(name.slice(2), value as EventListener);
  }
  element.append(...children.filter((child): child is Node | string => child !== false && child != null));
  return element;
}

export function setAttributes(element: Element, attributes: Record<string, string | number | boolean | undefined>): void {
  for (const [name, value] of Object.entries(attributes)) {
    if (value === undefined || value === false) element.removeAttribute(name);
    else element.setAttribute(name, value === true ? "" : String(value));
  }
}

let ids = 0;
/** An id for an element others refer to, such as a label. */
export const newId = (name: string) => `${name}-${++ids}`;

/** Moves focus among the items of one tab stop with the arrow keys, Home and End. Returns the new item, if any. */
export function arrowTarget<T extends Element>(event: KeyboardEvent, items: readonly T[], direction: "row" | "column"): T | undefined {
  if (event.ctrlKey || event.altKey || event.metaKey || event.shiftKey || !items.length) return;
  // Of their own tree: outside a shadow tree, the element that has it counts as the active one.
  const { activeElement } = items[0]!.getRootNode() as Document | ShadowRoot;
  const at = items.findIndex((item) => item === activeElement);
  const [back, forward] = direction === "row" ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
  const last = items.length - 1;
  if (event.key === back) return items[Math.max(0, at - 1)];
  if (event.key === forward) return items[Math.min(last, at + 1)];
  if (event.key === "Home") return items[0];
  if (event.key === "End") return items[last];
  return;
}

/**
 * Window pixels per CSS pixel of the page. Not 1 when the page is scaled with the CSS zoom property, as in the browser
 * preview: getBoundingClientRect then answers in window pixels, while styles count in the page's own.
 */
export function pageScale(): number {
  const root = document.documentElement;
  return root.getBoundingClientRect().width / root.offsetWidth || 1;
}
