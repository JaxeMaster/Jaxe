// What h() and the controls need of a document, for tests of what they show. Import it before a control.
import { registerHooks } from "node:module";

// Only Vite can load the icons.
registerHooks({
  resolve: (name, context, next) => (name.endsWith("/icons/index.ts") ? { url: "data:text/javascript,export const icon = () => null", shortCircuit: true } : next(name, context)),
});

export class Element extends EventTarget {
  children = [];
  attributes = {};
  dataset = {};
  hidden = false;
  value = "";
  style = { setProperty: () => {} };
  classList = { add: () => {}, remove: () => {}, toggle: () => {} };
  constructor(tag) {
    super();
    this.tag = tag;
  }
  append(...children) {
    this.children.push(...children.filter(Boolean));
  }
  insertBefore(child, next) {
    this.children.splice(next ? this.children.indexOf(next) : this.children.length, 0, child);
  }
  replaceChildren(...children) {
    this.children = [];
    this.append(...children);
  }
  setAttribute(name, value) {
    this.attributes[name] = value;
  }
  getAttribute(name) {
    return this.attributes[name] ?? null;
  }
  removeAttribute(name) {
    delete this.attributes[name];
  }
  toggleAttribute() {}
  /** The elements in it, itself included, that `is` says yes to. */
  all(is) {
    const inside = this.children.filter((child) => child instanceof Element).flatMap((child) => child.all(is));
    return is(this) ? [this, ...inside] : inside;
  }
  /** What is there to read. */
  get text() {
    if (this.hidden || this.attributes.hidden === "") return "";
    return (this.textContent ?? "") + this.children.map((child) => (child instanceof Element ? child.text : child)).join("");
  }
}

globalThis.document = { createElement: (tag) => new Element(tag), createTextNode: (text) => text, addEventListener: () => {} };
