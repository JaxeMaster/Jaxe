// The five saved setups, which both launchers keep in profiles.json (Update-SlotButtons and what is around it).
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { setTip } from "../../controls/tooltip.ts";
import { h, newId } from "../../dom.ts";
import { itemList, panel } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { t } from "../../state/i18n.ts";
import type { Setup } from "./facts.ts";
import { done } from "./reply.ts";
import { setupState } from "./texts.ts";

/** Rename-ProfileSlot. */
async function rename(app: App, slot: number, old: string): Promise<void> {
  const hint = newId("hint");
  const save = 1;
  const input = h("input", {
    class: "text",
    attrs: { type: "text", maxlength: 64, autofocus: true, autocomplete: "off", "aria-label": t("slot.rename"), "aria-describedby": hint },
    onfocus: () => input.select(),
    onkeydown: (event) => {
      if (event.key !== "Enter" || event.isComposing) return;
      event.preventDefault();
      input.closest("dialog")?.querySelector<HTMLElement>(".dialog-foot .accent")?.click();
    },
  });
  input.value = old;
  const body = h("div", { class: "play-rename" }, input, h("p", { attrs: { id: hint } }, t("slot.reset", `${t("slot.word")} ${slot}`)));
  const buttons = [{ text: t("slot.cancel") }, { text: t("slot.Save"), look: "accent" as const }];
  if ((await openDialog({ title: t("slot.rename"), width: 460, body, buttons })) !== save) return;
  await done(app.run("play.renameSlot", { slot, name: input.value.trim() }));
}

function setupRow(app: App, slot: number): View {
  const plain = `${t("slot.word")} ${slot}`;
  const title = h("span", { class: "play-setup-name" });
  const state = h("div", { class: "item-about" });
  let setup: Setup | undefined;
  const change = () => setup?.full && app.settings.editable && void rename(app, slot, setup.name ?? "");
  const edit = button({ glyph: "E70F", label: t("slot.rename"), look: "ghost", class: "square play-edit", click: change });
  const load = button({
    text: t("slot.Load"),
    glyph: "E896",
    click: async () => (await done(app.run("play.loadSlot", { slot }))) && app.toast(t("msg.slotLoaded", slot), "E896"),
  });
  const save = button({
    text: t("slot.Save"),
    glyph: "E74E",
    look: "ghost",
    click: async () => (await done(app.run("play.saveSlot", { slot }))) && app.toast(t("msg.slotSaved", slot), "E74E"),
  });
  const element = h(
    "div",
    {
      class: "item play-setup",
      onkeydown: (event) => {
        if (event.key !== "F2") return;
        event.preventDefault();
        change();
      },
    },
    h("div", { class: "item-text" }, h("div", { class: "item-title", ondblclick: change }, title, edit), state),
    h("div", { class: "action-row" }, load, save),
  );

  return {
    element,
    sync() {
      setup = app.facts.known.setups?.[slot - 1];
      const full = setup?.full ?? false;
      const name = setup?.name ?? plain;
      title.textContent = name;
      setTip(title, full ? `${name}\n${t("slot.hint")}` : undefined);
      state.textContent = setup ? setupState(full, setup.saved) : "";
      setTip(state, full ? setup!.profile : undefined);
      element.classList.toggle("empty", !full);
      edit.hidden = !full;
      const { editable } = app.settings;
      edit.disabled = save.disabled = !editable || !setup;
      load.disabled = !editable || !full;
      load.setAttribute("aria-label", `${t("slot.Load")}: ${name}`);
      save.setAttribute("aria-label", `${t("slot.Save")}: ${name}`);
      edit.setAttribute("aria-label", `${t("slot.rename")}: ${name}`);
    },
  };
}

export function setupsCard(app: App): View {
  const rows = [1, 2, 3, 4, 5].map((slot) => setupRow(app, slot));
  return {
    element: panel(t("sec.Saved setups"), itemList(...rows.map((row) => row.element))),
    sync: () => rows.forEach((row) => row.sync()),
  };
}
