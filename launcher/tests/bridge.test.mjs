import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import capability from "../src-tauri/capabilities/default.json" with { type: "json" };
import { previews } from "../src/areas/preview.ts";
import config from "../src-tauri/tauri.conf.json" with { type: "json" };
import { sources } from "./sources.mjs";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const kebab = (name) => name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);

test("the window has the permission for every Tauri call it makes, and no other", () => {
  const source = read("src/bridge/tauri.ts");
  const calls = [...source.matchAll(/\bwindow\.(\w+)\(/g)].map((m) => m[1]);
  const needed = new Set(calls.filter((name) => !name.startsWith("on")).map((name) => `core:window:allow-${kebab(name)}`));
  assert.ok(needed.has("core:window:allow-close"));
  if (source.includes("setZoom(")) needed.add("core:webview:allow-set-webview-zoom");
  needed.add("core:event:allow-listen").add("core:event:allow-unlisten");
  // Tauri's own scripts: a window closes with destroy once its close request was answered; the title bar drags it.
  needed.add("core:window:allow-destroy").add("core:window:allow-start-dragging").add("core:window:allow-internal-toggle-maximize");
  assert.deepEqual([...capability.permissions].sort(), [...needed].sort());
});

test("the backend has every command the window calls", () => {
  const called = [...read("src/bridge/tauri.ts").matchAll(/invoke\("(\w+)"/g)].map((m) => m[1]);
  const offered = [...read("src-tauri/src/lib.rs").matchAll(/backend::(\w+),/g)].map((m) => m[1]);
  assert.deepEqual(called.sort(), offered.sort());
});

test("the page may load and run only what is shipped with it", () => {
  const { csp } = config.app.security;
  assert.match(csp, /default-src 'self'/);
  assert.doesNotMatch(csp, /unsafe|https:|\*/);
});

test("every action the window asks for has an area in the backend and a stand-in in the preview", () => {
  const code = sources().join("\n");
  const asked = [...code.matchAll(/\.(?:run|job)(?:<[^(]*>)?\(\s*"([\w-]+)\.(\w+)"/g)].map((m) => [m[1], m[2]]);
  assert.ok(asked.length > 0);
  const areas = [.../^areas!\(([^)]*)\)/m.exec(read("src-tauri/src/actions.rs"))[1].matchAll(/\w+/g)].map((m) => m[0]);
  for (const [area, action] of asked) {
    assert.ok(areas.includes(area), `${area}.${action}`);
    assert.ok(action in (previews[area].actions ?? {}), `${area}.${action} in the preview`);
  }
});
