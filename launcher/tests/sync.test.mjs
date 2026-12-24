import assert from "node:assert/strict";
import { test } from "node:test";
import { stale } from "../tools/sync.mjs";

test("the schema and the translations are what release/jaxe.ps1 has now", { timeout: 300_000 }, () => {
  assert.deepEqual(stale(), [], 'run "pnpm sync"');
});
