import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { schema } from "../src/state/schema.ts";

test("the tools for shaders, settings, bindings and profiles have the names the Tools page asks for", () => {
  const names = schema.tools.map(({ name }) => name);
  const own = ["shaders", "transfer"].flatMap((area) => {
    const code = readFileSync(new URL(`../src/areas/${area}/index.ts`, import.meta.url), "utf8");
    return [...code.matchAll(/^    "([^"]+)": \{ run/gm)].map((m) => m[1]);
  });
  assert.equal(own.length, 16);
  assert.deepEqual(own.filter((name) => !names.includes(name)), []);
});
