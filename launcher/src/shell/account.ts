import type { App } from "../app.ts";
import type { Tester } from "../areas/reports/facts.ts";
import { loginText } from "../areas/reports/rules.ts";
import { setTip } from "../controls/tooltip.ts";
import { h } from "../dom.ts";
import { icon } from "../icons/index.ts";
import { t } from "../state/i18n.ts";

/**
 * Who is logged in with Fluxer, at the foot of the sidebar on every page. It opens the login's dialog, which has the way
 * out. Without a login there is nothing: only testers need one, and they find it under Tools. `leave` takes the focus
 * when the entry goes while it has it.
 */
export function account(app: App, leave: () => void) {
  const name = h("span", { class: "account-name" });
  const element = h(
    "button",
    { class: "button ghost account", attrs: { type: "button" }, onclick: () => app.tool("Tester Key") },
    h("span", { class: "account-mark" }, icon("fluxer", 18)),
    h("span", { class: "account-text" }, h("span", { class: "account-label" }, t("reports.account")), name),
  );
  element.hidden = true;
  let shown: Tester | undefined;
  return {
    element,
    sync: () => {
      const { tester } = app.facts.known;
      if (tester === shown) return;
      shown = tester;
      if (!tester?.loggedIn && document.activeElement === element) leave();
      element.hidden = !tester?.loggedIn;
      name.textContent = tester?.name ?? "–";
      element.setAttribute("aria-label", tester?.name ? `${t("reports.account")} ${tester.name}` : loginText(tester));
      setTip(element, loginText(tester));
    },
  };
}
