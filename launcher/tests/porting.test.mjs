import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { schema } from "../src/state/schema.ts";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const doc = read("../PORTING.md");

test("PORTING.md has every page, tool and parameter of the PowerShell launcher", () => {
  const parameters = /^param\(([^]*?)\)\r?$/m.exec(read("../../release/jaxe.ps1"))[1];
  const names = [...parameters.matchAll(/\$(\w+)\b(?=\s*[,=)]|$)/g)].map((m) => m[1]).filter((name) => name !== "false");
  assert.ok(names.includes("NoGui") && names.includes("PreviewLaunch"), names.join());
  assert.deepEqual(names.filter((name) => !doc.includes(`\`-${name}`)), []);
  assert.deepEqual(schema.pages.filter((page) => !doc.includes(`\n| ${page.key} |`)).map((page) => page.key), []);
  assert.deepEqual(schema.tools.filter((tool) => !doc.includes(`| ${tool.group} | ${tool.name} |`)).map((tool) => tool.name), []);
});
