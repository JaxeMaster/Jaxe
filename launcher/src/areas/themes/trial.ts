// "Keep this look?" A theme with css or a layout of its own can make the window unusable, so it is only kept when the
// player says so in time, like a new screen resolution in Windows. The backend counts too: without an answer from here
// it goes back as well.
// The css can also lie: a "Go back" painted over "Keep it". So the answer that keeps a theme only counts while no css of a
// theme is on the page. With css, "Keep it" takes that away and asks once more.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { stayAbove } from "../../controls/dialog.ts";
import { h, newId } from "../../dom.ts";
import { t } from "../../state/i18n.ts";
import type { Themes } from "./facts.ts";
import { putCss, refuse, takeCss } from "./look.ts";
import { focused, openShelter } from "./shelter.ts";

type Trial = NonNullable<Themes["trial"]>;

export function startTrials(app: App, signal: AbortSignal): void {
  let open: { number: number; close(): void } | undefined;
  /** Ones the player answered, until the backend has heard of it. */
  let answered = 0;

  function ask({ id, number, seconds }: Trial, again?: { x: number; y: number }): void {
    const name = app.facts.known.themes?.list.find((one) => one.id === id)?.name ?? id;
    const before = focused();
    const begun = performance.now();
    const end = begun + seconds * 1000;
    const [title, about] = [newId("title"), newId("about")];
    let clicked = { x: 0, y: 0 };
    const left = h("span", { class: "themes-left", attrs: { "aria-hidden": "true" } });

    const goBack = () => {
      answered = number;
      close();
      refuse(number);
      putCss();
      void app.run("themes.back", { number });
    };
    const keep = async () => {
      if (!again && takeCss()) {
        close();
        return ask({ id, number, seconds }, clicked);
      }
      answered = number;
      close();
      putCss();
      if ((await app.run("themes.keep", { number })) !== undefined) app.toast(t("ui.themeSet", name), "E790");
    };
    // Enter does not keep a theme that nobody can read.
    const first = button({ text: t("themes.goBack"), glyph: "E7A7", click: goBack });
    const second = button({ text: t("themes.keep"), glyph: "E73E", look: "accent", click: () => void keep() });
    // The other way round the second time: whoever only clicks on in the same place goes back.
    const row = h("div", { class: "action-row" }, ...(again ? [second, first] : [first, second]));
    const box = h(
      "div",
      {
        class: "themes-trial",
        attrs: { role: "alertdialog", "aria-labelledby": title, "aria-describedby": about },
        onkeydown: (event) => {
          if (event.key !== "Escape") return;
          event.preventDefault();
          event.stopPropagation();
          goBack();
        },
      },
      left,
      h(
        "div",
        { class: "themes-trial-text" },
        h("h2", { attrs: { id: title } }, t("themes.keepAsk", name)),
        h("p", { attrs: { id: about } }, again ? t("themes.keepSure") : t("themes.keepAbout", seconds)),
      ),
      row,
    );
    // The second click of two was meant for what stood there before.
    box.addEventListener(
      "click",
      (event) => {
        clicked = { x: event.clientX, y: event.clientY };
        if (event.detail && performance.now() - begun < 400) event.stopPropagation();
      },
      { capture: true },
    );
    const shelter = openShelter("trial", box);
    shelter.paint(app.settings.values.Theme ?? "");
    shelter.put({ inset: "auto 0 24px", width: "fit-content", "max-width": "calc(100% - 32px)", margin: "0 auto" });
    // Css can have moved the first question, by the size of its font for one.
    if (again && second.contains(shelter.root.elementFromPoint(again.x, again.y))) row.replaceChildren(first, second);
    const below = stayAbove(() => {
      shelter.raise();
      first.focus();
    });
    // Esc over a dialog, when nothing in here has the focus.
    shelter.root.addEventListener("cancel", goBack, { capture: true });
    const count = () => {
      const rest = Math.max(0, Math.ceil((end - performance.now()) / 1000));
      left.textContent = String(rest);
      if (!rest) goBack();
    };
    const timer = setInterval(count, 200);
    const close = () => {
      clearInterval(timer);
      below();
      open = undefined;
      const hadFocus = shelter.root.activeElement !== null;
      shelter.close();
      if (hadFocus && before?.isConnected) before.focus();
    };
    open = { number, close };
    count();
  }

  const sync = () => {
    const trial = app.facts.known.themes?.trial;
    if (open && open.number !== trial?.number) {
      const { number, close } = open;
      close();
      // The backend went back by itself.
      if (!trial) refuse(number);
      putCss();
    }
    if (trial && !open && trial.number !== answered) ask(trial);
  };
  const facts = app.facts.subscribe((name) => name === "themes" && sync());
  signal.addEventListener("abort", () => (facts(), open?.close(), putCss()));
  sync();
}
