// The controls of the theme editor, made from schema/theme.json: one for each kind of value.
import { button } from "../../controls/button.ts";
import { arrowTarget, h, newId, setAttributes } from "../../dom.ts";
import { t } from "../../state/i18n.ts";
import { startOf, type CustomTheme } from "../../theme/theme.ts";
import { cssValue, type Token } from "../../theme/tokens.ts";
import { hardToRead, toHex } from "./colors.ts";
import { valueOf, type Part, type Value } from "./draft.ts";

export interface Field {
  element: HTMLElement;
  /** What a search looks through. */
  words: string;
  /** Shows the theme. A text the player is still typing stays. */
  sync(theme: CustomTheme): void;
}

export interface Owner {
  set(part: Part, value: Value | undefined): void;
  /** What a colour comes to that the theme does not set. */
  color(token: Token): string;
  picture(): Promise<string | undefined>;
}

const names: Record<string, string> = { name: "themes.name", author: "themes.author", base: "themes.base", css: "themes.css" };

/** What the player calls a part of a theme. */
export const partName = (part: Part): string => t(names[part] ?? `themes.token.${part.split(".")[1]}`);

/** A line with a name, the way back to the base theme's value, and the control beside or under them. */
function line(name: string, kind: string, id: string, clear: (() => void) | undefined, ...controls: HTMLElement[]) {
  const label = h("label", { class: "themes-label", attrs: { id: `${id}-label`, for: id } }, name);
  const reset = button({ glyph: "E777", label: t("themes.resetOne", name), look: "ghost", class: "square themes-reset", click: () => clear?.() });
  const hint = h("p", { class: "themes-hint", attrs: { id: `${id}-hint`, hidden: true } });
  const element = h("div", { class: `themes-field ${kind}` }, label, ...controls, reset, hint);
  return {
    element,
    own: (is: boolean) => {
      // The focus does not get lost with the button that had it.
      if (!is && reset.matches(":focus")) element.querySelector<HTMLElement>("input, textarea, [role='radio'][tabindex='0']")?.focus();
      reset.disabled = !is || !clear;
      element.classList.toggle("own", is);
    },
    say: (text: string | undefined, bad = false) => {
      hint.textContent = text ?? "";
      hint.hidden = !text;
      hint.classList.toggle("bad", bad);
    },
  };
}

interface TextOptions {
  part: Part;
  name: string;
  input: HTMLInputElement | HTMLTextAreaElement;
  /** The value for what is typed. "wrong" when it is none; undefined for the base theme's. */
  read(text: string): Value | undefined | "wrong";
  /** What to write instead. */
  need: string;
  owner: Owner;
}

/** A box to type in. What does not fit stays in it with a word about it, and the theme keeps the value before. */
function typed({ part, name, input, read, need, owner }: TextOptions, kind: string, ...others: HTMLElement[]) {
  const id = newId("theme");
  input.id = id;
  setAttributes(input, { autocomplete: "off", spellcheck: "false", "aria-describedby": `${id}-hint` });
  let shown: Value | undefined;
  let wrong = false;
  // A theme always has a name.
  const own = line(name, kind, id, part === "name" ? undefined : () => owner.set(part, undefined), ...others, input);
  const show = (value: Value | undefined) => {
    shown = value;
    wrong = false;
    input.value = String(value ?? "");
    input.removeAttribute("aria-invalid");
  };
  input.addEventListener("input", () => {
    const value = read(input.value.trim());
    wrong = value === "wrong";
    setAttributes(input, { "aria-invalid": wrong ? "true" : undefined });
    if (wrong) own.say(need, true);
    else {
      own.say(undefined);
      shown = value as Value | undefined;
      owner.set(part, shown);
    }
  });
  return {
    ...own,
    get wrong() {
      return wrong;
    },
    sync: (theme: CustomTheme) => {
      const value = valueOf(theme, part);
      own.own(value !== undefined);
      if (value !== shown) {
        show(value);
        own.say(undefined);
      }
    },
  };
}

/** `28d7fe` is a colour too. */
const readColor = (token: Token) => (text: string) => (text ? (cssValue(token, text.startsWith("#") ? text : `#${text}`) ?? "wrong") : undefined);

function colorField(part: Part, token: Token, name: string, owner: Owner): Field {
  const [group] = part.split(".");
  const input = h("input", { class: "text mono", attrs: { type: "text", maxlength: 9 } });
  const well = h("input", { class: "themes-well", attrs: { type: "color", "aria-label": t("themes.pickColor", name) } });
  let opacity = "";
  // The dialog for it has no opacity, so a colour one can see through keeps its own.
  well.addEventListener("input", () => owner.set(part, well.value + opacity));
  const field = typed({ part, name, input, read: readColor(token), need: t("themes.need.color"), owner }, "color", well);
  return {
    element: field.element,
    words: `${name} ${token.id}`,
    sync: (theme) => {
      field.sync(theme);
      const own = valueOf(theme, part);
      const hex = toHex(typeof own === "string" ? own : owner.color(token)) ?? "#000000";
      well.value = hex.slice(0, 7);
      const alpha = hex.slice(7);
      opacity = alpha === "00" ? "" : alpha;
      input.placeholder = alpha === "00" ? t("themes.clear") : hex;
      if (field.wrong) return;
      // At the colour the player set, at the text's when it is both.
      const isOwn = (id: string) => valueOf(theme, `${group}.${id}`) !== undefined;
      const [worst] = hardToRead(theme)
        .filter(({ text, back }) => token.id === (isOwn(text) ? text : back))
        .sort((one, other) => one.ratio - other.ratio);
      if (!worst) return field.say(undefined);
      const [text, back] = [t(`themes.token.${worst.text}`), t(`themes.token.${worst.back}`)];
      field.say(t("themes.contrast", text, back, (Math.floor(worst.ratio * 10) / 10).toFixed(1)));
    },
  };
}

const withUnit = (value: number, unit = "") => (unit === "%" ? `${value} %` : unit ? `${value} ${unit}` : String(value));

function numberField(part: Part, token: Token, name: string, owner: Owner): Field {
  const id = newId("theme");
  const [min, max] = [token.min!, token.max!];
  const input = h("input", {
    class: "slider",
    attrs: { id, type: "range", min, max, step: token.step ?? 1 },
    oninput: () => owner.set(part, input.valueAsNumber),
  });
  const value = h("output", { class: "themes-value", attrs: { for: id } });
  const own = line(name, "number", id, () => owner.set(part, undefined), value, input);
  return {
    element: own.element,
    words: `${name} ${token.id}`,
    sync: (theme) => {
      const set = valueOf(theme, part);
      const now = typeof set === "number" ? set : Number(startOf(theme).get(token.id) ?? token.default);
      input.valueAsNumber = now;
      input.style.setProperty("--part", String((now - min) / (max - min)));
      value.textContent = withUnit(now, token.unit);
      input.setAttribute("aria-valuetext", value.textContent);
      own.own(set !== undefined);
    },
  };
}

function choiceField(part: Part, token: Token, name: string, owner: Owner): Field {
  const id = newId("theme");
  const items = token.choices!.map((choice) => {
    const item = h("button", { class: "seg-item", attrs: { type: "button", role: "radio" }, onclick: () => owner.set(part, choice) }, t(`themes.choice.${token.id}.${choice}`));
    item.dataset.value = choice;
    return item;
  });
  const group = h(
    "div",
    {
      class: "seg",
      attrs: { id, role: "radiogroup", "aria-labelledby": `${id}-label` },
      onkeydown: (event) => {
        const next = arrowTarget(event, items, "row") ?? arrowTarget(event, items, "column");
        if (!next) return;
        event.preventDefault();
        next.focus();
        next.click();
      },
    },
    ...items,
  );
  const own = line(name, "choice", id, () => owner.set(part, undefined), group);
  return {
    element: own.element,
    words: `${name} ${token.id}`,
    sync: (theme) => {
      const set = valueOf(theme, part);
      for (const item of items) {
        const on = item.dataset.value === (set ?? token.default);
        setAttributes(item, { "aria-checked": String(on), tabindex: on ? 0 : -1 });
      }
      own.own(set !== undefined);
    },
  };
}

/** Some that come with Windows. Any other installed one can be typed. */
const FONTS = ["Aptos", "Arial", "Bahnschrift", "Calibri", "Cascadia Mono", "Comic Sans MS", "Consolas", "Georgia", "Impact", "Segoe UI", "Sitka Text", "Tahoma", "Times New Roman", "Trebuchet MS", "Verdana"];
export const fontList = (): HTMLElement => h("datalist", { attrs: { id: "themes-fonts" } }, ...FONTS.map((font) => h("option", { attrs: { value: font } })));

function fontField(part: Part, token: Token, name: string, owner: Owner): Field {
  const input = h("input", { class: "text", attrs: { type: "text", maxlength: 200, list: "themes-fonts" } });
  const read = (text: string) => (!text ? undefined : cssValue(token, text) === undefined ? "wrong" : text);
  const field = typed({ part, name, input, read, need: t("themes.need.font"), owner }, "wide");
  return {
    element: field.element,
    words: `${name} ${token.id}`,
    sync: (theme) => {
      input.placeholder = String(startOf(theme).get(token.id) ?? token.default).split(",")[0]!.replaceAll('"', "");
      field.sync(theme);
    },
  };
}

function gradientField(part: Part, token: Token, name: string, owner: Owner): Field {
  const input = h("textarea", { class: "text mono", attrs: { rows: 3, maxlength: 2000, placeholder: "linear-gradient(135deg, #0b1020, #28d7fe)" } });
  const read = (text: string) => (!text ? undefined : cssValue(token, text) === undefined ? "wrong" : text);
  const field = typed({ part, name, input, read, need: t("themes.need.gradient"), owner }, "wide");
  return { element: field.element, words: `${name} ${token.id}`, sync: field.sync };
}

/** Of what is in a data address: four of its letters are three bytes. */
function size(image: string): string {
  const bytes = (image.length - image.indexOf(",")) * 0.75;
  return bytes < 1024 * 1024 ? `${Math.ceil(bytes / 1024)} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

function imageField(part: Part, token: Token, name: string, owner: Owner): Field {
  const id = newId("theme");
  const picture = h("img", { class: "themes-picture", attrs: { alt: "" } });
  const pick = button({
    text: t("themes.imagePick"),
    glyph: "E8B7",
    click: async () => {
      const image = await owner.picture();
      if (image) owner.set(part, image);
    },
  });
  pick.id = id;
  pick.setAttribute("aria-label", `${t("themes.imagePick")}: ${name}`);
  const own = line(name, "wide", id, () => owner.set(part, undefined), picture, pick);
  let shown: Value | undefined;
  return {
    element: own.element,
    words: `${name} ${token.id}`,
    sync: (theme) => {
      const set = valueOf(theme, part);
      own.own(set !== undefined);
      picture.hidden = set === undefined;
      own.say(set === undefined ? undefined : t("themes.imageKept", size(String(set))));
      if (set !== shown && set !== undefined) picture.src = String(set);
      shown = set;
    },
  };
}

export function tokenField(group: string, token: Token, owner: Owner): Field {
  const part = `${group}.${token.id}`;
  const make = { color: colorField, number: numberField, choice: choiceField, font: fontField, gradient: gradientField, image: imageField }[token.type];
  return make(part, token, partName(part), owner);
}

/** The name of the theme or of the one who made it. */
export function wordsField(part: "name" | "author", owner: Owner): Field {
  const input = h("input", { class: "text", attrs: { type: "text", maxlength: 60 } });
  const name = partName(part);
  // An empty name is not saved, but it can be there while another one is typed.
  const read = (text: string) => (text || part === "author" ? text || undefined : "wrong");
  const field = typed({ part, name, input, read, need: t("themes.need.name"), owner }, `wide ${part}`);
  return { element: field.element, words: name, sync: field.sync };
}

/** Text the browser gets as it is. `leave` goes on to what comes after the box. */
export function cssField(owner: Owner, leave: () => void): Field & { say(problem: string | undefined): void } {
  const id = newId("theme");
  const input = h("textarea", {
    class: "text mono themes-css",
    attrs: { id, rows: 12, wrap: "off", spellcheck: "false", autocomplete: "off", "aria-describedby": `${id}-keys ${id}-hint` },
    oninput: () => owner.set("css", input.value || undefined),
    onkeydown: (event) => {
      if (event.ctrlKey || event.altKey || event.metaKey || event.isComposing) return;
      if (event.key === "Escape") {
        event.stopPropagation();
        leave();
      } else if (event.key === "Tab" && !event.shiftKey) {
        // The old command keeps the browser's own undo, which setting the value would lose.
        document.execCommand("insertText", false, "  ");
      } else return;
      event.preventDefault();
    },
  });
  const own = line(partName("css"), "wide", id, () => owner.set("css", undefined), input);
  own.element.append(h("p", { class: "themes-hint", attrs: { id: `${id}-keys` } }, t("themes.cssKeys")));
  return {
    element: own.element,
    words: `${partName("css")} css`,
    sync: (theme) => {
      const css = String(valueOf(theme, "css") ?? "");
      own.own(css !== "");
      if (css !== input.value) input.value = css;
    },
    say: (problem) => {
      own.say(problem, true);
      setAttributes(input, { "aria-invalid": problem ? "true" : undefined });
    },
  };
}
