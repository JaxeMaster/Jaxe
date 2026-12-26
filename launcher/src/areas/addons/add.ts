// A mod of the player's own from a file. The backend picks the file, in a dialog of Windows or from a drop on the
// window, and shows what it found as `adding`; this side only names that look by its number. src-tauri/src/addons/add.rs
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { actionRow, factList, item, itemList, note, panel } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import { same } from "../../state/values.ts";
import type { AddPlan, LoadedMod } from "./facts.ts";

/** Bytes as a person reads them. */
export function sizeText(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${Math.ceil(bytes / 1024)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
}

/** "Your own mods" on the Mods page. */
export function addCard(app: App): View {
  const add = button({ text: t("addons.add.button"), glyph: "E710", look: "accent", click: () => void app.job("addons.pickMod") });
  const open = button({ text: t("tool.Open Mods Folder"), glyph: "E8B7", click: () => void app.run("addons.openMods") });
  const about = h("p", { class: "addons-about" }, t("addons.add.about"));
  // No file can be dropped on a page in a browser: its path would not reach anyone.
  const drop = !app.preview && h("div", { class: "addons-drop" }, icon("E896", 22), h("div", {}, h("p", { class: "addons-drop-title" }, t("addons.add.drop")), h("p", {}, t("addons.add.dropAbout"))));
  return { element: panel(t("addons.add.title"), h("div", { class: "addons-add" }, about, drop, actionRow(add, open))), sync: () => {} };
}

const hash = (sha: string) => h("code", { class: "addons-sha" }, sha);

/** One mod the engine would load: its name, what its version resource says, and its hash. */
function loaded({ name, size, version, product, sha256 }: LoadedMod): HTMLElement {
  const stated = (text: string) => text || t("addons.add.unknown");
  const facts = factList([
    [t("addons.add.version"), stated(version)],
    [t("addons.add.product"), stated(product)],
    [t("addons.add.size"), sizeText(size)],
  ]);
  return item({ glyph: "E8A5", title: name, text: h("div", { class: "addons-loaded" }, facts, hash(sha256)) });
}

const listed = (title: string, lines: readonly string[]) => note(h("div", {}, h("p", {}, title), ...lines.map((line) => h("p", { class: "addons-path" }, line))), "warn");

/** What the dialog shows of a look at a file. */
export function reviewBody(plan: AddPlan, modsOff: boolean, tick: HTMLInputElement): HTMLElement {
  // A single mod is the picked file itself.
  const packed = plan.mods.length !== 1 || plan.mods[0]!.sha256 !== plan.sha256;
  const file = packed && factList([[t("addons.add.source"), plan.source], [t("addons.add.size"), sizeText(plan.size)], [t("addons.add.sha"), hash(plan.sha256)]]);
  return h(
    "div",
    { class: "addons-review" },
    file,
    h("h3", { class: "eyebrow" }, t("addons.add.loads")),
    itemList(...plan.mods.map(loaded)),
    plan.with.length > 0 && h("p", { class: "addons-with" }, h("span", {}, t("addons.add.with")), ` ${plan.with.join(", ")}`),
    packed && h("p", { class: "addons-about" }, plan.files === 1 ? t("addons.add.countOne", sizeText(plan.bytes)) : t("addons.add.count", plan.files, sizeText(plan.bytes))),
    plan.replaces.length > 0 && listed(t("addons.add.replaces"), plan.replaces),
    ...plan.shared.map(([name, owner]) => note(t("addons.add.shared", name, owner))),
    plan.shadows.length > 0 && listed(t("addons.add.shadows"), plan.shadows),
    ...plan.off.map((name) => note(t("addons.add.off", name))),
    modsOff && note(t("addons.add.modsOff")),
    note(t("addons.add.warning"), "warn"),
    h("label", { class: "check addons-tick" }, tick, h("span", { class: "check-box" }, icon("E73E", 14)), h("span", {}, t("addons.add.tick"))),
  );
}

/** Shows what adding the file would do. Nothing is added without the tick and the button. */
async function review(app: App, plan: AddPlan): Promise<void> {
  const tick = h("input", { attrs: { type: "checkbox" } });
  const body = reviewBody(plan, same(app.settings.values["Mods"] ?? "", "Off"), tick);
  const answer = openDialog({
    title: t("addons.add.review"),
    width: 640,
    body,
    buttons: [{ text: t("addons.add.confirm"), look: "accent" }, { text: t("tk.cancel"), first: true }],
  });
  // The dialog is in the page by now: its first button waits for the tick.
  const confirm = body.closest("dialog")?.querySelector<HTMLButtonElement>(".dialog-foot .button");
  const sync = () => confirm && (confirm.disabled = !tick.checked);
  tick.addEventListener("change", sync);
  sync();
  try {
    if ((await answer) === 0 && tick.checked) await app.job("addons.addMod", { id: plan.id, sure: true });
  } finally {
    // The backend's copy of the file goes, whether it was added or not.
    await app.run("addons.forgetMod", { id: plan.id });
  }
}

let shown: number | undefined;

/** Opens the dialog for each new look at a file, wherever it came from. */
export function followAdds(app: App, signal: AbortSignal, show: (app: App, plan: AddPlan) => unknown = review): void {
  const look = () => {
    const plan = app.facts.known.addons?.adding;
    if (!plan || plan.id === shown) return;
    shown = plan.id;
    void show(app, plan);
  };
  signal.addEventListener("abort", app.facts.subscribe((name) => name === "addons" && look()));
  look();
}
