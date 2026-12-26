// How saved values relate to what a row shows and offers: the rules of Set-Val, Read-Form, Get-BaseVal and Show-Tier
// in release/jaxe.ps1.
import places from "../../schema/places.json" with { type: "json" };
import { defaults, schema, type Row } from "./schema.ts";

export type Values = Readonly<Record<string, string>>;
export type Changes = Record<string, string>;

export const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
export const withoutStar = (value: string) => value.replace(/^★\s*/, "");

/** Whether a setting that is On or Off is on. Someone may have typed "on" into the file. */
export const isOn = (values: Values, key: string) => same(values[key] ?? "", "On");

const isUltrawide = (value: string) => !same(value, "Off") && schema.ultrawide.some((size) => same(size, value));

/** A StreamBudget set by hand, "1650" or "1650 MB", as the row lists it. */
function megabytes(value: string): string | undefined {
  const amount = /^(\d+)(?:\s*MB)?$/i.exec(value)?.[1];
  return amount && Number(amount) > 0 ? `${amount} MB` : undefined;
}

/** What the row can be set to. An amount set by hand joins the list, before its last entry. */
export function choices(row: Row, values: Values): readonly string[] {
  const own = row.key === "StreamBudget" ? megabytes(values[row.key] ?? "") : undefined;
  if (!own || row.choices.includes(own)) return row.choices;
  return [...row.choices.slice(0, -1), own, ...row.choices.slice(-1)];
}

/** A choice of AmdNrQuickNr that only the PowerShell launcher has, as in src-tauri/src/neural/quick.rs. Saved, it counts as Off. */
export const GONE = "Native Mochi";

/** The choice a row shows for the saved values, also the one that is gone. An unknown value shows as the first choice. */
export function shown(row: Row, values: Values): string {
  let value = values[row.key] ?? defaults[row.key] ?? "";
  if (row.kind === "text") return value.trim();
  if (row.key === "Language") value = schema.languages.find((l) => same(l.name, value))?.label ?? value;
  if (row.key === "Resolution" && isUltrawide(values.Ultrawide ?? "Off")) value = values.Ultrawide!;
  const list = choices(row, values);
  const plain = withoutStar(value);
  return (
    list.find((c) => c === value) ??
    list.find((c) => same(c, value)) ??
    list.find((c) => same(withoutStar(c), plain)) ??
    (row.key === "StreamBudget" ? list.find((c) => c === megabytes(value)) : undefined) ??
    (row.key === "AmdNrQuickNr" && same(value, GONE) ? GONE : undefined) ??
    list[0] ??
    ""
  );
}

/** The keys to save when the player picks `choice`. */
export function changesFor(row: Row, choice: string): Changes {
  if (row.key === "Resolution") {
    // An earlier size must not stay behind as a height limit nobody sees.
    return isUltrawide(choice) ? { Resolution: "Profile", Ultrawide: choice } : { Resolution: choice, Ultrawide: "Off" };
  }
  if (row.key === "Language") {
    return { Language: schema.languages.find((l) => l.label === choice)?.name ?? "English" };
  }
  return { [row.key]: choice };
}

/** Get-LinkedFrameGen: what the other of the two rows for frame generation has to be. */
function linkedFrameGen(key: string, choice: string): string {
  if (key === "FrameGen") {
    const count = /^XeSS (?:([34])x \(OptiScaler\)|([56])x \(AMD-NR\))$/i.exec(choice);
    return count ? `XeFG ${count[1] ?? count[2]}x` : "Off";
  }
  const count = /^XeFG ([2-6])x$/i.exec(choice)?.[1];
  if (count) return `XeSS ${count}x${{ 3: " (OptiScaler)", 4: " (OptiScaler)", 5: " (AMD-NR)", 6: " (AMD-NR)" }[count] ?? ""}`;
  return same(choice, "FSR-FG 2x") ? "FSR 2x" : "Off";
}

/**
 * The keys to save when the player picks `choice` in the row itself: Invoke-RowChanged also moves the settings that go
 * with it. Going back to the default changes only the row's own.
 */
export function picked(row: Row, choice: string, values: Values): Changes {
  const own = changesFor(row, choice);
  if (row.key === "Upscaler" || row.key === "Taa") {
    const upscaler = own.Upscaler ?? values.Upscaler ?? "";
    const taa = own.Taa ?? values.Taa ?? "";
    if ((same(upscaler, "FSR") || same(upscaler, "XeSS")) && (same(taa, "Native TAA (no upscaler)") || same(taa, "Off"))) {
      if (row.key === "Upscaler") return { ...own, Taa: "Default" };
      if (same(values.FrameGen ?? defaults.FrameGen!, "Off")) return { ...own, Upscaler: "Off" };
    }
  }
  if (row.key === "FrameGen") return { ...own, AmdNrFgMode: linkedFrameGen(row.key, choice) };
  if (row.key === "AmdNrFgMode") return { ...own, FrameGen: linkedFrameGen(row.key, choice) };
  // A runtime picked by hand would go on without the quick selector.
  if (row.key === "AmdNrQuickNr" && same(choice, "Off")) return { ...own, AmdNrRuntime: "Off" };
  if (row.key === "AmdNrOtterRR" && same(choice, "On")) return { ...own, AmdNrEnabled: "On" };
  return own;
}

/** Theme and Language are taste, not tweaks: they are never counted, marked or reset. */
export const isCounted = (row: Row) => row.key !== "Theme" && row.key !== "Language";

export const isChanged = (row: Row, values: Values) => isCounted(row) && !same(shown(row, values), row.base);

/** What "Reset tab" saves for these rows. */
export function resetChanges(list: Iterable<Row>): Changes {
  return Object.assign({}, ...[...list].filter(isCounted).map((row) => changesFor(row, row.base)));
}

export interface Availability {
  enabled: boolean;
  /** Why not, a text key. It replaces the row's hint. */
  why?: string;
  /** It is off, but the player can still set it back to its default. */
  resets?: boolean;
}

/** Whether the row does anything with the other settings as they are. */
export function availability(row: Row, values: Values): Availability {
  if (row.key === "UpscaleQuality") {
    const enabled = !["off", "game"].includes((values.Upscaler ?? "").toLowerCase());
    return { enabled, ...(!enabled && { why: "app.noUpscaler" }), resets: true };
  }
  if (row.key === "ShaderOptimizer" && /(^|;)\s*JAXE_PROBE_OPT=/i.test(values.Extra ?? "")) {
    return { enabled: false, why: "probe.override", resets: true };
  }
  return { enabled: true };
}

/** `is_place` in schema.rs. */
function isPlace(entry: string): boolean {
  const at = entry.indexOf("=");
  const name = entry.slice(0, Math.max(at, 0)).trim().toUpperCase();
  const value = entry.slice(at + 1).trim();
  return (
    places.endings.some((end) => name.endsWith(end)) || places.names.includes(name) || /[\\/:]|\.dll$|^\.+$/i.test(value)
  );
}

/** The Advanced switches that `before` has not and that name a file, a folder or an address: `new_places` in schema.rs. */
export function newPlaces(before: string, now: string): string[] {
  const entries = (list: string) => list.split(";").map((entry) => entry.trim());
  const known = entries(before);
  return entries(now).filter((entry) => isPlace(entry) && !known.includes(entry));
}

/**
 * Advanced switches as the file has them after a save: without empty entries and without the scripted input of a Tune
 * run. `accept_switches` in schema.rs cleans them once for the file and `Settings::read` once more when it is read, and
 * the second time finds what the first left: the `;` of `A=1; `, whose last entry was a space.
 */
export function savedSwitches(typed: string): string {
  const once = (list: string) => list.split(";").filter((entry) => entry && !/^\s*JAXE_INPUT_SCRIPT=/i.test(entry)).join(";").trim();
  let now = typed;
  for (let next = once(now); next !== now; next = once(now)) now = next;
  return now;
}

/** The switch list with `name=value` in it once: an earlier entry of the same switch goes, the others stay. */
export function withSwitch(list: string, name: string, value: string): string {
  const kept = list
    .split(";")
    .map((entry) => entry.trim())
    .filter((entry) => entry && !same(entry.slice(0, name.length + 1), `${name}=`));
  return [...kept, `${name}=${value}`].join(";");
}
