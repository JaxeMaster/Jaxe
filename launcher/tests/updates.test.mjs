import assert from "node:assert/strict";
import { test } from "node:test";
import { blocks, spans } from "../src/areas/updates/markdown.ts";
import { notesElements } from "../src/areas/updates/notes.ts";
import english from "../src/locales/en.json" with { type: "json" };

const plain = (parts) => parts.map(({ text }) => text).join("");
const looks = (line) => spans(line).map(({ text, look }) => (look ? `${look}:${text}` : text));

/** What h() needs of a document. It keeps which elements, attributes and texts were made. */
class Element {
  constructor(tag) {
    Object.assign(this, { tag, attributes: {}, children: [], style: { setProperty: (name, value) => (this.attributes[name] = value) } });
  }
  setAttribute(name, value) {
    this.attributes[name] = value;
  }
  addEventListener() {
    assert.fail("notes do nothing");
  }
  append(...children) {
    this.children.push(...children);
  }
  all() {
    return [this, ...this.children.filter((child) => child instanceof Element).flatMap((child) => child.all())];
  }
  text() {
    return this.children.map((child) => (child instanceof Element ? child.text() : child)).join("");
  }
}
function draw(text) {
  globalThis.document = { createElement: (tag) => new Element(tag) };
  const root = new Element("div");
  root.append(...notesElements(blocks(text)));
  delete globalThis.document;
  return root;
}

test("a line has bold, italic and code; what is not closed stays as it is", () => {
  assert.deepEqual(looks("**Pan** across the *carpet* with `JAXE_A=0`."), ["strong:Pan", " across the ", "em:carpet", " with ", "code:JAXE_A=0", "."]);
  assert.deepEqual(looks("**a `b` c**"), ["strong:a ", "code:b", "strong: c"]);
  assert.deepEqual(looks("JAXE_THEME_ACCENT / JAXE_THEME_BG and _so_"), ["JAXE_THEME_ACCENT / JAXE_THEME_BG and ", "em:so"]);
  assert.deepEqual(looks("2 * 3 * 4, **open and *also"), ["2 * 3 * 4, **open and *also"]);
  assert.deepEqual(looks(String.raw`\*not\* \[a\](b) 5 < 6`), ["*not* [a](b) 5 < 6"]);
  assert.deepEqual(looks("****"), ["****"]);
});

test("a link and a picture are only their words, whatever they lead to", () => {
  assert.deepEqual(looks("Fix ([#657](<https://github.com/x/y/pull/657>), [**all**](javascript:void))"), ["Fix (#657, ", "strong:all", ")"]);
  assert.equal(plain(spans("[a](javascript:alert(1))")), "[a](javascript:alert(1))");
  assert.equal(plain(spans('[a](https://x "title") ![b](file:///c:/x.png) [c](<\\\\server\\share>)')), "a b c");
  assert.equal(plain(spans("[no link] (here)")), "[no link] (here)");
});

test("lines become headings, lists, tables and code", () => {
  const text = ["# One", "Text", "", "- a", "  more of a", "  - b", "2. c", "---", "| | x |", "|---|:-:|", "| **y** | 1 |", "```sh", "# no heading", "", "**", "```", "<!-- hidden", "too --> end"].join("\r\n");
  assert.deepEqual(
    blocks(text).map((block) => [block.kind, block.depth, block.mark, block.kind === "code" ? block.text : block.rows ? block.rows.map((row) => row.map(plain)) : plain(block.text)].filter((part) => part !== undefined)),
    [
      ["heading", "One"],
      ["text", "Text"],
      ["item", 0, "a more of a"],
      ["item", 1, "b"],
      ["item", 0, "2.", "c"],
      ["table", [["", "x"], ["y", "1"]]],
      ["code", "# no heading\n\n**"],
      ["text", "end"],
    ],
  );
  assert.deepEqual(blocks("```\nnever closed"), [{ kind: "code", text: "never closed" }]);
  assert.deepEqual(blocks(" \n\n"), []);
});

test("the launcher's own list keeps its title and its numbered chapters", () => {
  const list = blocks(english["log.mods"], true);
  assert.equal(list[0].kind, "title");
  const chapters = list.filter(({ kind }) => kind === "chapter");
  assert.deepEqual(chapters.map(({ mark }) => mark), chapters.map((_, i) => String(i + 1)));
  assert.ok(chapters.length > 5);
  // Nothing of it is taken for Markdown by mistake.
  const words = (text) => text.replace(/^\s*(?:-+$|- |\d+\. )/gm, "").replace(/\s+/g, " ").trim();
  assert.equal(words(list.map(({ text }) => plain(text)).join("\n")), words(english["log.mods"]));
});

test("hostile notes make only plain elements without links, scripts or attributes of their own", () => {
  const text = [
    "<script>alert(1)</script>",
    "## <img src=x onerror=alert(1)>",
    '- <a href="javascript:alert(1)">press</a>',
    "[press](javascript:alert`1`)",
    "![x](https://example.com/seen.png)",
    "| <iframe src=//example.com> | </td><style>*{display:none}</style> |",
    "```\n</pre><script>alert(1)</script>\n```",
    "<!-- --><svg/onload=alert(1)><!--",
    "**<b onclick=x>**",
  ].join("\n");
  const root = draw(text);
  const allowed = new Set(["div", "h2", "h3", "p", "ul", "li", "span", "strong", "em", "code", "pre", "table", "thead", "tbody", "tr", "th", "td"]);
  for (const element of root.all()) {
    assert.ok(allowed.has(element.tag), element.tag);
    assert.deepEqual(Object.keys(element.attributes).filter((name) => name !== "--depth"), []);
  }
  assert.match(root.text(), /<script>alert\(1\)<\/script>/);
});

test("no text keeps the window busy", () => {
  const size = 60_000;
  const parts = ["*", "**a ", "_a", "`", "`a", "[", "[a](", "[a](<", "![", "[a](b \"", "\\", "<!--", "<!-- -->", "|", "| ", "#", "- ", "1. ", "*a **b _c __d ", "**a** *b* ", "[*a*](b)", " ", "a "];
  for (const part of parts) {
    for (const text of [part.repeat(size / part.length), `${part}\n`.repeat(size / (part.length + 1)), `- a\n${`  ${part}\n`.repeat(size / (part.length + 3))}`]) {
      const start = process.cpuUsage();
      blocks(text);
      const { user, system } = process.cpuUsage(start);
      const took = (user + system) / 1000;
      assert.ok(took < 1000, `${JSON.stringify(part)}: ${took} ms`);
    }
  }
});
