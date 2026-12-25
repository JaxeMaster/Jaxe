import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { availability } from "../src/state/rules.ts";
import { rows, schema } from "../src/state/schema.ts";

const { row } = rows.get("ShaderOptimizer");
const at = (values, facts = {}) => availability(row, { values, facts, rx6000: false });

test("the shader optimizer is off when Auto picks the older engine for RX 6000 cards", () => {
  assert.deepEqual(at({ Engine: "Auto" }, { shaders: { rx6000: true } }), { enabled: false, why: "probe.newest" });
  assert.deepEqual(at({ Engine: "Auto", Extra: "JAXE_PROBE_OPT=1" }, { shaders: { rx6000: true } }).why, "probe.newest");
});

test("the shader optimizer follows the other settings with the current engine, or before the engine is known", () => {
  for (const facts of [{ shaders: { rx6000: false } }, {}]) {
    assert.equal(at({ Engine: "Auto" }, facts).enabled, true);
    assert.equal(at({ Engine: "Auto", Extra: "JAXE_PROBE_OPT=1" }, facts).why, "probe.override");
  }
});

test("the tools for shaders, settings, bindings and profiles have the names the Tools page asks for", () => {
  const names = schema.tools.map(({ name }) => name);
  const own = ["shaders", "transfer"].flatMap((area) => {
    const code = readFileSync(new URL(`../src/areas/${area}/index.ts`, import.meta.url), "utf8");
    return [...code.matchAll(/^    "([^"]+)": \{ run/gm)].map((m) => m[1]);
  });
  assert.equal(own.length, 16);
  assert.deepEqual(own.filter((name) => !names.includes(name)), []);
});
