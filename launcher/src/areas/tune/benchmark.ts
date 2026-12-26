// Starting the benchmark. With the RX 6000 engine picked it is asked every time, and accepted by holding the button
// down, so that it is read and not clicked away. Its report opens when it is scored.
import type { App } from "../../app.ts";
import { openDialog } from "../../controls/dialog.ts";
import { h, newId } from "../../dom.ts";
import { say, t } from "../../state/i18n.ts";
import { showHistory } from "./history.ts";
import { showReport } from "./report.ts";

/** Milliseconds. */
const HOLD = 3000;

export async function startBenchmark(app: App): Promise<void> {
  const other = app.settings.values.Engine?.toLowerCase() === "rx 6000 build";
  if (other && !(await accepts())) return;
  const before = app.facts.known.benchmark;
  if (!(await app.job("tune.benchmark", { accepted: other }))) return;
  // Only of this run: one that the player chose not to start leaves the last one's.
  const scored = app.facts.known.benchmark;
  if (scored && scored !== before) await showReport(app, scored.id, showHistory, scored.notes.map(say));
}

async function accepts(): Promise<boolean> {
  const held = new AbortController();
  const why = newId("tune");
  const body = h(
    "div",
    { class: "tune-consent" },
    h("div", { attrs: { id: why } }, h("p", { class: "tune-consent-title" }, t("tune.rx6000.title")), h("p", {}, t("tune.rx6000.why")), h("p", {}, t("tune.rx6000.how"))),
    holdButton(t("tune.rx6000.hold"), why, () => held.abort()),
  );
  await openDialog({ title: t("tune.rx6000.dialog"), width: 560, body, buttons: [{ text: t("tk.cancel"), first: true }], signal: held.signal });
  return held.signal.aborted;
}

/** Does something once it was held down long enough, by pointer or with Space or Enter. */
function holdButton(text: string, describedBy: string, done: () => void): HTMLElement {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const hold = () => {
    if (timer !== undefined) return;
    element.classList.add("held");
    timer = setTimeout(done, HOLD);
  };
  const release = () => {
    clearTimeout(timer);
    timer = undefined;
    element.classList.remove("held");
  };
  const isPress = ({ key }: KeyboardEvent) => key === " " || key === "Enter";
  const element = h(
    "button",
    {
      class: "tune-hold",
      attrs: { type: "button", "aria-describedby": describedBy },
      onpointerdown: (event) => event.button === 0 && hold(),
      onpointerup: release,
      onpointerleave: release,
      onpointercancel: release,
      onkeydown: (event) => isPress(event) && hold(),
      onkeyup: (event) => isPress(event) && release(),
      onblur: release,
    },
    h("span", { class: "tune-hold-text" }, text),
  );
  element.style.setProperty("--hold", `${HOLD}ms`);
  return element;
}
