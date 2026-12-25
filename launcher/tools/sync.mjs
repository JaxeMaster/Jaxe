// Regenerates schema/settings.json, schema/addons.json and src/locales/*.json from release/jaxe.ps1 and release/launcher/*.ps1.
//
//   pnpm sync           writes the files
//   pnpm sync --check   only reports files that are out of date (exit code 1)
//
// Run it after a change to the PowerShell launcher's settings, texts or themes. tests/sync.test.mjs runs the check.
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { runScript } from "./powershell.mjs";

const launcher = join(dirname(fileURLToPath(import.meta.url)), "..");
const release = join(launcher, "..", "release");

/** Everything the PowerShell launcher declares, read from its source by a script of tools/. */
export function extract(script = "extract.ps1") {
  const dir = mkdtempSync(join(tmpdir(), "jaxe-sync-"));
  try {
    const out = join(dir, "launcher.json");
    runScript(join(launcher, "tools", script), ["-Release", release, "-Out", out]);
    return JSON.parse(readFileSync(out, "utf8"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

// Two spaces, with lists of plain values and small objects on one line, so a changed choice is a one-line diff.
function format(value, indent = "") {
  const flat = JSON.stringify(value);
  if (value === null || typeof value !== "object") return flat;
  const items = Array.isArray(value) ? value : Object.values(value);
  const plain = items.every((v) => v === null || typeof v !== "object");
  if (!items.length || (plain && Array.isArray(value))) return Array.isArray(value) ? `[${items.map((v) => JSON.stringify(v)).join(", ")}]` : "{}";
  const deeper = `${indent}  `;
  const lines = Array.isArray(value)
    ? value.map((v) => deeper + format(v, deeper))
    : Object.entries(value).map(([k, v]) => `${deeper}${JSON.stringify(k)}: ${format(v, deeper)}`);
  const [open, close] = Array.isArray(value) ? "[]" : "{}";
  return `${open}\n${lines.join(",\n")}\n${indent}${close}`;
}

// GitHub blocks the download of Native Mochi since 2026-12-22 (HTTP 451, DMCA), so this launcher does not have it.
const withoutIt = {
  "help.AmdNrInterleave": (text) => text.replace(" in Native Mochi", ""),
  "help.AmdNrWorkingScale": (text) => text.replace(" Auto uses 100% in Native Mochi.", ""),
  "help.AmdNrQuickNr": (text) => text.replace(" Native Mochi runs directly in Jaxe on RX 7000 and 9000.", "").replace("Both cost", "It costs"),
};

/** Without the choice, without its own texts, and without what the other texts say about it. A translation that does goes. */
function withoutNativeMochi({ locales, ...schema }) {
  const rows = schema.pages.flatMap((page) => page.sections.flatMap((section) => section.rows));
  const row = rows.find(({ key }) => key === "AmdNrQuickNr");
  row.choices = row.choices.filter((choice) => choice !== "Native Mochi");
  for (const [code, texts] of Object.entries(locales)) {
    for (const [key, text] of Object.entries(texts)) {
      if (code === "en" && key in withoutIt) texts[key] = withoutIt[key](text);
      if (key.startsWith("nr.native") || texts[key].includes("Native Mochi")) delete texts[key];
    }
  }
  const gone = Object.keys(withoutIt).filter((key) => !(key in locales.en));
  if (gone.length) throw new Error(`These texts name Native Mochi in another way now: ${gone.join(", ")}`);
  return { locales, ...schema };
}

/** The generated files by path, relative to launcher/. */
export function generate() {
  const { locales, ...schema } = withoutNativeMochi(extract());
  const files = { "schema/settings.json": `${format(schema)}\n`, "schema/addons.json": `${format(extract("addons.ps1"))}\n` };
  for (const [code, texts] of Object.entries(locales)) {
    const sorted = Object.fromEntries(Object.entries(texts).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
    files[`src/locales/${code}.json`] = `${JSON.stringify(sorted, null, 2)}\n`;
  }
  return files;
}

/** The files on disk that differ from what the source gives now. `root` is launcher/, or a test's own folder. */
export function stale(files = generate(), root = launcher) {
  const names = Object.keys(files).filter((name) => {
    const path = join(root, name);
    return !existsSync(path) || readFileSync(path, "utf8").replaceAll("\r\n", "\n") !== files[name];
  });
  const extra = readdirSync(join(root, "src", "locales"))
    .map((name) => `src/locales/${name}`)
    .filter((name) => !(name in files));
  return [...names, ...extra];
}

/** Writes what is out of date and returns it. The others keep the line ends Git gave them. */
export function update(files = generate(), root = launcher) {
  const changed = stale(files, root);
  for (const name of changed) if (name in files) writeFileSync(join(root, name), files[name]);
  return changed;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const files = generate();
  if (process.argv.includes("--check")) {
    const changed = stale(files);
    if (changed.length) {
      console.error(`Out of date: ${changed.join(", ")}. Run "pnpm sync" in launcher/.`);
      process.exit(1);
    }
    console.log("The schema and the translations match release/jaxe.ps1, apart from Native Mochi.");
  } else {
    const changed = update(files);
    console.log(changed.length ? `Updated ${changed.join(", ")}` : "Nothing changed.");
    const orphans = changed.filter((name) => !(name in files));
    if (orphans.length) console.log(`Not made from the source any more, delete: ${orphans.join(", ")}`);
  }
}
