// "AI assistants" on the System page: adds the launcher to Claude Code and Codex, and takes it out again.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { combo } from "../../controls/combo.ts";
import { h, newId } from "../../dom.ts";
import { itemList, note, panel } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type { Client, Level } from "./facts.ts";
import { manual } from "./manual.ts";
import { type Act, levelOf, offers } from "./rules.ts";

const names: Record<Client["id"], string> = { claude: "Claude Code", codex: "Codex" };
const levels: readonly Level[] = ["Read", "Settings", "Play"];
/** The pick outlives the page, not the window: what is added has its level in the assistant's own file. */
let picked: Level | undefined;

const levelName = (level: Level) => t({ Read: "mcp.level.read", Settings: "mcp.level.settings", Play: "mcp.level.play" }[level]);

function stateText({ id, state, level, file }: Client, wanted: Level): string {
  switch (state) {
    case "missing":
      return t("mcp.missing", names[id]);
    case "free":
      return t("mcp.free");
    case "added":
      return !level || level === wanted ? t("mcp.isAdded") : t("mcp.isDifferent", levelName(level));
    case "moved":
      return t("mcp.moved");
    case "other":
      return t("mcp.other");
    case "unreadable":
      return t("mcp.unreadable", file);
  }
}

/** One assistant: its name, its state, and what can be done about that. */
function clientRow(app: App, id: Client["id"]) {
  const name = newId("assistant");
  const about = h("div", { class: "item-about", attrs: { role: "status" } });
  let level: Level = "Settings";
  // The first does the next useful thing, the second takes an entry out that could also be updated.
  const own = [0, 1].map(() => {
    const labelId = newId("assistant-act");
    const label = h("span", { attrs: { id: labelId } });
    let act: Act | undefined;
    const element = button({
      click: () => {
        if (act === "remove") void app.job("mcp.remove", { client: id });
        else if (act) void app.job("mcp.add", { client: id, level });
      },
    });
    element.append(label);
    // "Remove Claude Code", in every language.
    element.setAttribute("aria-labelledby", `${labelId} ${name}`);
    const show = (next: Act | undefined) => {
      act = next;
      element.hidden = !next;
      if (next) label.textContent = t({ add: "mcp.add", update: "btn.update", remove: "tk.remove" }[next]);
    };
    return { element, show };
  });
  return {
    element: h("div", { class: "item" }, h("div", { class: "item-text" }, h("div", { class: "item-title", attrs: { id: name } }, names[id]), about), ...own.map((button) => button.element)),
    sync(client: Client, wanted: Level) {
      level = wanted;
      const text = stateText(client, wanted);
      // Only when it is another one: a screen reader reads it out again each time it is set.
      if (about.textContent !== text) about.textContent = text;
      const acts = offers(client, wanted);
      own.forEach((button, i) => button.show(acts[i]));
    },
  };
}

export function assistantsCard(app: App): View {
  const [title, about] = [newId("level"), newId("level-about")];
  const clients = () => app.facts.known.mcp?.clients ?? [];
  const choices = levels.map(levelName);
  // One after the other, and only the last pick: the arrow keys pass by the ones between.
  let last: Promise<unknown> = Promise.resolve();
  const choose = (name: string) => {
    const level = (picked = levels[choices.indexOf(name)]!);
    sync();
    last = last.then(() => {
      const late = clients().some((client) => client.state === "added" && client.level !== level);
      return late && level === picked && app.job("mcp.level", { level });
    });
  };
  const level = combo({ key: "", choices, labelledBy: title, describedBy: about, pick: choose });
  const rows = { claude: clientRow(app, "claude"), codex: clientRow(app, "codex") };
  const byHand = manual(app);
  const element = panel(
    t("mcp.title"),
    h(
      "div",
      { class: "mcp-card" },
      h("p", { class: "mcp-about", attrs: { id: about } }, t("mcp.about")),
      itemList(
        h("div", { class: "item mcp-level" }, h("div", { class: "item-text" }, h("div", { class: "item-title", attrs: { id: title } }, t("mcp.level"))), level.element),
        rows.claude.element,
        rows.codex.element,
      ),
      byHand.element,
      note(t("mcp.note")),
    ),
  );

  function sync(): void {
    const known = clients();
    element.hidden = !known.length;
    const wanted = levelOf(known, picked);
    level.show(levelName(wanted), choices);
    for (const client of known) rows[client.id].sync(client, wanted);
    byHand.sync(app.facts.known.mcp?.program ?? "", wanted);
  }

  // The player may have changed something in the assistant meanwhile.
  const look = () => {
    if (app.settings.state !== "none") void app.run("mcp.look");
  };
  window.addEventListener("focus", look);
  look();
  return { element, sync, close: () => window.removeEventListener("focus", look) };
}
