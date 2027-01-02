import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { schema } from "../src/state/schema.ts";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const doc = read("../PORTING.md");

/** The names in `param()` of the PowerShell launcher. */
function parameters() {
  const all = /^param\(([^]*?)\)\r?$/m.exec(read("../../release/jaxe.ps1"))[1];
  return [...all.matchAll(/\$(\w+)\b(?=\s*[,=)]|$)/g)].map((m) => m[1]).filter((name) => name !== "false");
}

test("PORTING.md has every page, tool and parameter of the PowerShell launcher", () => {
  const names = parameters();
  assert.ok(names.includes("NoGui") && names.includes("PreviewLaunch"), names.join());
  assert.deepEqual(names.filter((name) => !doc.includes(`\`-${name}`)), []);
  assert.deepEqual(schema.pages.filter((page) => !doc.includes(`\n| ${page.key} |`)).map((page) => page.key), []);
  assert.deepEqual(schema.tools.filter((tool) => !doc.includes(`| ${tool.group} | ${tool.name} |`)).map((tool) => tool.name), []);
});

// -Classic opens the window of jaxe.ps1 itself although this launcher is there, so this one does not have it.
test("only -Mcp and -DefaultTheme are parameters that the PowerShell launcher does not have", () => {
  const cli = read("../src-tauri/src/cli.rs");
  const named = [...cli.matchAll(/^    \("(\w+)", Kind::\w+\),$/gm), ...cli.matchAll(/\bname\.eq_ignore_ascii_case\("(\w+)"\)/g)];
  const ours = [...new Set(named.map((m) => m[1]))];
  assert.deepEqual(parameters().filter((name) => !ours.includes(name) && name !== "Classic"), []);
  const own = ours.filter((name) => !parameters().includes(name));
  assert.ok(own.includes("Mcp"));
  assert.deepEqual(own.filter((name) => name !== "Mcp" && name !== "DefaultTheme"), []);
  assert.deepEqual(own.filter((name) => !doc.includes(`\`-${name}`)), []);
});
