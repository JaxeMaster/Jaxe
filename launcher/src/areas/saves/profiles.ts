// Show-IdentityPicker: chooses, makes, copies and renames save profiles.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h, newId } from "../../dom.ts";
import { actionRow, note } from "../../pages/parts.ts";
import { say, t, type Text } from "../../state/i18n.ts";

/** What `saves.profiles` answers. */
export interface Profiles {
  /** Empty when the active one is not there. */
  active: string;
  profiles: { id: string; name: string }[];
  /** Why nothing can be played until another one is chosen. */
  problem: Text | null;
}

export type ProfileChange = { what: "new" | "copy" | "rename" | "select"; id: string; name: string };

export async function openProfiles(app: App): Promise<void> {
  const known = await app.run<Profiles>("saves.profiles");
  if (!known) return;
  const done = new AbortController();
  const [group, label] = [newId("profile"), newId("name")];
  const choices = known.profiles.map(({ id, name }, i) => {
    const input = h("input", { attrs: { type: "radio", name: group, value: id } });
    input.checked = id === known.active;
    input.autofocus = known.active ? input.checked : i === 0;
    return { input, element: h("label", { class: "saves-profile" }, input, h("span", { class: "saves-mark" }), h("span", { class: "saves-name" }, name)) };
  });
  const name = h("input", { class: "text", attrs: { type: "text", id: label, maxlength: 24, autocomplete: "off", spellcheck: "false" } });

  let working = false;
  const change = async (what: ProfileChange["what"]) => {
    if (working) return;
    working = true;
    const id = choices.find(({ input }) => input.checked)?.input.value ?? "";
    // It stays open when that did not work, so the name can be corrected.
    if (await app.job("saves.profile", { what, id, name: name.value } satisfies ProfileChange)) done.abort();
    working = false;
  };
  const body = h(
    "div",
    { class: "saves-profiles" },
    known.problem && note(say(known.problem), "warn"),
    h("fieldset", {}, h("legend", {}, t("save.choose")), h("div", { class: "saves-choices" }, ...choices.map(({ element }) => element))),
    h("label", { attrs: { for: label } }, t("save.name")),
    h(
      "div",
      { class: "saves-new" },
      name,
      actionRow(
        button({ text: t("save.New"), click: () => void change("new") }),
        button({ text: t("save.Copy active"), click: () => void change("copy") }),
        button({ text: t("save.Rename"), click: () => void change("rename") }),
      ),
    ),
  );
  await openDialog({
    title: t("tool.Save Profiles"),
    width: 730,
    body,
    signal: done.signal,
    buttons: [{ text: t("save.Select"), look: "accent", click: () => void change("select") }, { text: t("fb.cancel") }],
  });
}
