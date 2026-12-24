import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { stale, update } from "../tools/sync.mjs";

test("the schema and the translations are what release/jaxe.ps1 has now", { timeout: 300_000 }, () => {
  assert.deepEqual(stale(), [], 'run "pnpm sync"');
});

test("a sync leaves files alone that only have the line ends of a Windows checkout", () => {
  const root = mkdtempSync(join(tmpdir(), "jaxe-sync-test-"));
  try {
    mkdirSync(join(root, "schema"));
    mkdirSync(join(root, "src", "locales"), { recursive: true });
    const same = join(root, "schema", "settings.json");
    const old = join(root, "src", "locales", "en.json");
    writeFileSync(same, "{\r\n}\r\n");
    writeFileSync(old, "{}\r\n");
    const files = { "schema/settings.json": "{\n}\n", "src/locales/en.json": '{"a": "b"}\n' };
    assert.deepEqual(update(files, root), ["src/locales/en.json"]);
    assert.equal(readFileSync(same, "utf8"), "{\r\n}\r\n", "Git would list it as changed");
    assert.equal(readFileSync(old, "utf8"), files["src/locales/en.json"]);
    assert.deepEqual(update(files, root), []);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
