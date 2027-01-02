// "Add it by hand": what to type or paste so that an assistant starts this launcher, for those the launcher does not know.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { segmented } from "../../controls/radio.ts";
import { h, newId } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { t } from "../../state/i18n.ts";
import type { Level } from "./facts.ts";
import { type Kind, kinds, snippets } from "./snippets.ts";

const kindName = (kind: Kind) => ({ claude: "Claude Code", codex: "Codex", other: t("mcp.manual.other") })[kind];

export function manual(app: App) {
  const [title, about] = [newId("manual"), newId("manual-about")];
  const names = kinds.map(kindName);
  let kind: Kind = "claude";
  let server: { program: string; level: Level } = { program: "", level: "Read" };
  let shown = "";

  const pick = segmented({
    key: "",
    choices: names,
    labelledBy: title,
    describedBy: about,
    pick: (name) => {
      kind = kinds[names.indexOf(name)]!;
      draw();
    },
  });
  const list = h("div", { class: "mcp-snippets" });
  const element = h(
    "details",
    { class: "mcp-manual" },
    h("summary", {}, icon("E70D", 12), h("span", { attrs: { id: title } }, t("mcp.manual"))),
    h("p", { class: "mcp-about", attrs: { id: about } }, t("mcp.manual.about")),
    pick.element,
    list,
  );

  async function copy(text: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(text);
      app.toast(t("mcp.copied"), "E8C8");
    } catch {
      app.toast(t("mcp.copyFailed"), "E7BA");
    }
  }

  function draw(): void {
    pick.show(kindName(kind), names);
    const parts = snippets(kind, server.program, server.level);
    // Only when it is another one: what is marked in it stays marked, and the focus stays on its button.
    const now = JSON.stringify([kind, parts]);
    if (now === shown) return;
    shown = now;
    list.replaceChildren(
      ...parts.map(({ label, text }) => {
        const [name, act] = [newId("snippet"), newId("snippet-copy")];
        const press = button({ glyph: "E8C8", click: () => void copy(text) });
        press.append(h("span", { attrs: { id: act } }, t("mcp.copy")));
        press.setAttribute("aria-labelledby", `${act} ${name}`);
        return h(
          "div",
          { class: "mcp-snippet" },
          h("div", { class: "mcp-snippet-head" }, h("p", { attrs: { id: name } }, t(label)), press),
          // It can be wider than the card, and the arrow keys move it.
          h("pre", { attrs: { tabindex: 0, role: "group", "aria-labelledby": name } }, text),
        );
      }),
      ...(kind === "claude" && parts.length > 1 ? [h("p", { class: "mcp-about" }, t("mcp.manual.again"))] : []),
      h("p", { class: "mcp-about" }, t(kind === "other" ? "mcp.manual.names" : parts.length > 1 ? "mcp.manual.after" : "mcp.manual.afterFile")),
    );
  }

  return {
    element,
    sync(program: string, level: Level): void {
      server = { program, level };
      // Without a path that can be written down there is nothing to show.
      element.hidden = !program;
      if (program) draw();
    },
  };
}
