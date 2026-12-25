// How saved values relate to what a row shows and offers: the rules of Set-Val, Read-Form, Get-BaseVal and Show-Tier
// in release/jaxe.ps1.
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

/** The choice a row shows for the saved values. An unknown value shows as the first choice. */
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
    list[0] ??
    ""
  );
}

/** The keys to save when the player picks `choice`. */
export function changesFor(row: Row, choice: string): Changes {
  if (row.key === "Resolution") {
    return isUltrawide(choice) ? { Ultrawide: choice } : { Resolution: choice, Ultrawide: "Off" };
  }
  if (row.key === "Language") {
    return { Language: schema.languages.find((l) => l.label === choice)?.name ?? "English" };
  }
  return { [row.key]: choice };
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

/** Whether the row does anything with the other settings as they are. `rx6000`: that older engine is installed. */
export function availability(row: Row, values: Values, rx6000: boolean): Availability {
  if (row.key === "UpscaleQuality") {
    return { enabled: !["off", "game"].includes((values.Upscaler ?? "").toLowerCase()) };
  }
  if (row.key === "ShaderOptimizer") {
    if (rx6000 && same(values.Engine ?? "", "RX 6000 build")) return { enabled: false, why: "probe.newest" };
    if (/(^|;)\s*JAXE_PROBE_OPT=/i.test(values.Extra ?? "")) return { enabled: false, why: "probe.override" };
  }
  return { enabled: true };
}

/** The switch list with `name=value` in it once: an earlier entry of the same switch goes, the others stay. */
export function withSwitch(list: string, name: string, value: string): string {
  const kept = list
    .split(";")
    .map((entry) => entry.trim())
    .filter((entry) => entry && !same(entry.slice(0, name.length + 1), `${name}=`));
  return [...kept, `${name}=${value}`].join(";");
}

/** The value a switch has in the list. The last entry wins, as when the launcher applies them. */
export function switchValue(list: string, name: string): string | undefined {
  const entry = list
    .split(";")
    .map((e) => e.trim())
    .findLast((e) => same(e.slice(0, name.length + 1), `${name}=`));
  return entry?.slice(name.length + 1);
}
