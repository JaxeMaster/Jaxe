// Show-ModOrder: which mods the engine loads, in which order, and what each one needs first.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { showQuestion } from "../../shell/jobs.ts";
import { t } from "../../state/i18n.ts";

interface Rule {
  name: string;
  on: boolean;
  needs: string;
}

interface Line {
  element: HTMLElement;
  /** As the backend wants it: the place in the list it gave stands for the name. */
  pick(): { id: number; on: boolean; needs: string };
  /** Shows which way it can go from here. */
  place(at: number, count: number): void;
}

function line({ name, on, needs }: Rule, id: number, move: (by: number) => void): Line {
  const load = h("input", { attrs: { type: "checkbox", autofocus: id === 0 } });
  load.checked = on;
  const first = h("input", {
    class: "text mono",
    attrs: { type: "text", maxlength: 2000, spellcheck: "false", autocomplete: "off", placeholder: t("addons.orderNeeds"), "aria-label": t("addons.orderNeedsOf", name) },
  });
  first.value = needs;
  const up = button({ glyph: "E70D", label: t("addons.orderUp", name), look: "ghost", class: "square addons-up", click: () => move(-1) });
  const down = button({ glyph: "E70D", label: t("addons.orderDown", name), look: "ghost", class: "square", click: () => move(1) });
  const element = h(
    "li",
    {
      class: "addons-line",
      onkeydown: (event) => {
        if (!event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
        event.preventDefault();
        move(event.key === "ArrowUp" ? -1 : 1);
      },
    },
    h("label", { class: "check" }, load, h("span", { class: "check-box" }, icon("E73E", 14)), h("span", { class: "addons-name" }, name)),
    first,
    h("div", { class: "addons-moves" }, up, down),
  );
  return {
    element,
    pick: () => ({ id, on: load.checked, needs: first.value.replace(/\p{Cc}/gu, " ") }),
    place: (at, count) => {
      // The button stays the one with the focus at the end of the list, so it is only marked as off.
      up.setAttribute("aria-disabled", String(at === 0));
      down.setAttribute("aria-disabled", String(at === count - 1));
    },
  };
}

export async function openModOrder(app: App): Promise<void> {
  const rules = await app.run<Rule[]>("addons.order");
  if (!rules) return;
  if (!rules.length) {
    await showQuestion({ kind: "info", lines: [{ key: "addons.orderNone", args: [] }], buttons: [{ key: "app.ok", args: [] }] });
    return;
  }

  const told = h("p", { class: "addons-told", attrs: { role: "status" } });
  const list = h("ol", { class: "card addons-order", attrs: { "aria-label": t("tool.Mod Order") } });
  const lines = rules.map((rule, id): Line => line(rule, id, (by) => move(id, by)));
  const order = [...lines];
  const place = () => order.forEach((one, at) => one.place(at, order.length));

  function move(id: number, by: number): void {
    const one = lines[id]!;
    const from = order.indexOf(one);
    const to = from + by;
    if (to < 0 || to >= order.length) return;
    order.splice(to, 0, ...order.splice(from, 1));
    // The neighbour goes past it, so the focus stays where it is.
    const other = order[from]!.element;
    if (by < 0) one.element.after(other);
    else one.element.before(other);
    place();
    one.element.scrollIntoView({ block: "nearest" });
    told.textContent = t("addons.orderPlace", rules![id]!.name, to + 1, order.length);
  }

  list.append(...lines.map(({ element }) => element));
  place();
  const done = new AbortController();
  const save = async () => {
    const saved = await app.run("addons.saveOrder", order.map((one) => one.pick()));
    // Refused: what was typed stays there.
    if (saved !== undefined) done.abort();
  };
  await openDialog({
    title: t("tool.Mod Order"),
    width: 720,
    body: h("div", { class: "addons-order-body" }, h("p", { class: "addons-about" }, t("tooldesc.Mod Order")), list, told),
    buttons: [{ text: t("app.ok"), look: "accent", click: () => void save() }, { text: t("tk.cancel") }],
    signal: done.signal,
  });
}
