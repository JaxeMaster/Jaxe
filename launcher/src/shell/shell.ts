// Puts the window together and keeps its parts in step with the settings.
import type { App } from "../app.ts";
import { areas, each } from "../areas/index.ts";
import { resetLook } from "../areas/themes/look.ts";
import type { Bridge, Frame, Refusal } from "../bridge/index.ts";
import { toaster } from "../controls/toast.ts";
import { h } from "../dom.ts";
import { pageView } from "../pages/page.ts";
import { resultsFor } from "../pages/results.ts";
import type { View } from "../pages/row.ts";
import { t } from "../state/i18n.ts";
import type { FactStore } from "../state/facts.ts";
import type { Jobs } from "../state/jobs.ts";
import { isChanged, type World } from "../state/rules.ts";
import { rows, schema } from "../state/schema.ts";
import type { Settings, Update } from "../state/settings.ts";
import { isOn } from "../state/values.ts";
import { banner } from "./banner.ts";
import { dock } from "./dock.ts";
import { inspector } from "./inspector.ts";
import { jobPanel, showFailure } from "./jobs.ts";
import { startKeyboard } from "./keyboard.ts";
import { sidebar } from "./sidebar.ts";
import { titlebar } from "./titlebar.ts";

/** What stays the same when the window is built again in another language. */
export interface Place {
  page: string;
  query: string;
  /** The setting whose control has the focus. */
  focus?: string;
  scroll: number;
}

export interface Shell {
  toast(text: string, glyph?: string): void;
  sync(update: Update): void;
  place(): Place;
  close(): void;
}

export interface ShellOptions {
  bridge: Bridge;
  frame: Frame;
  settings: Settings;
  facts: FactStore;
  jobs: Jobs;
  version: string;
  start: Place;
}

export function openShell(host: HTMLElement, { bridge, frame, settings, facts, jobs, version, start }: ShellOptions): Shell {
  const stop = new AbortController();
  const { signal } = stop;
  const messages = toaster();
  let page = start.page;
  let query = "";
  let view: View | undefined;

  const world = (): World => ({ values: settings.values, facts: facts.known });

  async function run<T>(name: string, input: unknown = null): Promise<T | undefined> {
    // The backend works with what jaxe.ini has.
    await settings.flush();
    try {
      return (await bridge.run(name, input)) as T;
    } catch (reason) {
      const { kind, lines } = { kind: "unknown", lines: [], ...(reason as Partial<Refusal>) };
      if (kind === "busy") messages.show(t("app.busy"), "E946");
      else if (kind === "unknown" && bridge.preview) messages.show(t("app.previewOnly"), "E946");
      else if (kind === "unknown") {
        console.error(name, reason);
        showFailure([]);
      } else if (lines.length) showFailure(lines);
      return;
    }
  }

  const app: App = {
    settings,
    facts,
    jobs,
    world,
    run,
    job: async (name, input) => {
      const id = await run<number>(name, input);
      return typeof id === "number" && (await jobs.end(id));
    },
    cancel: () => bridge.cancel(),
    tool: (name) => {
      const [tool] = each("tools", name);
      const why = tool?.blocked?.(app);
      if (tool && !why) void tool.run(app);
      else messages.show(why ?? t("app.actionFailed"), "E946");
    },
    version,
    preview: bridge.preview,
    toast: messages.show,
    edit: (changes) => settings.edit(changes),
    show: (key) => {
      if (query) bar.clear();
      query = "";
      page = key;
      draw();
    },
    describe: (key) => help.show(key),
    open: (item) =>
      void bridge.open(item).catch((reason) => {
        messages.show(t(reason === "missing" && item === "bindings" ? "ctl.noBindings" : "app.openFailed"), "E7BA");
      }),
  };

  const bar = titlebar({ frame, preview: bridge.preview, toast: messages.show, search: (text) => find(text), signal });
  const side = sidebar(app);
  const help = inspector(app);
  const alert = banner(app);
  const launch = dock(app, jobPanel(app, bridge, signal), signal);
  const results = resultsFor(app);
  const content = h("div", { class: "page" });
  const scroll = h("main", { class: "scroll", attrs: { tabindex: -1 }, onscroll: () => fade() }, content);
  const body = h("div", { class: "body" }, alert.element, scroll, help.element, messages.element);
  const element = h("div", { class: "app" }, side.element, bar.element, body, launch.element);

  // The page fades out above the dock. The fade ends where the page does, so its last card is never dimmed.
  const fade = () => {
    const rest = scroll.scrollHeight - scroll.clientHeight - scroll.scrollTop;
    scroll.style.setProperty("--fade", `${Math.max(0, Math.min(48, rest))}px`);
  };
  const resized = new ResizeObserver(fade);
  resized.observe(scroll);
  resized.observe(content);

  function draw(animate = true): void {
    const current = schema.pages.find((p) => p.key === page)!;
    view?.close?.();
    view = query ? results(query) : pageView(app, current);
    view.sync();
    content.replaceChildren(view.element);
    if (animate) view.element.classList.add("enter");
    body.classList.toggle("with-help", query !== "" || current.settings);
    side.select(query ? undefined : page, page);
    help.show(undefined);
    scroll.scrollTop = 0;
  }

  function find(text: string): void {
    const next = text.trim();
    if (next === query) return;
    const began = !query;
    query = next;
    draw(began || !next);
  }

  function counts(): Map<string, number> {
    const result = new Map<string, number>();
    for (const { row, page: own } of rows.values()) {
      if (isChanged(row, world())) result.set(own.key, (result.get(own.key) ?? 0) + 1);
    }
    return result;
  }

  function sync(update: Update): void {
    view?.sync();
    help.sync(update.keys);
    alert.sync();
    const changed = counts();
    side.count(changed);
    launch.sync(changed);
    body.classList.toggle("hide-help", isOn(settings.values, "AutoHideHelp"));
  }

  const known = facts.subscribe(() => sync({ keys: new Set(), from: "status" }));
  const news = jobs.subscribe(({ type }) => {
    if (type === "started" || type === "ended") launch.sync();
  });
  signal.addEventListener("abort", () => (known(), news()));

  startKeyboard(
    {
      search: bar.focus,
      leave: () => {
        if (bar.isFocused() || query) {
          bar.restore("");
          side.focus();
        } else if (document.activeElement instanceof HTMLInputElement) side.focus();
      },
      play: launch.play,
      step: (by) => {
        const at = schema.pages.findIndex((p) => p.key === page);
        app.show(schema.pages[(at + by + schema.pages.length) % schema.pages.length]!.key);
      },
      show: app.show,
      plainTheme: () => void resetLook(app),
    },
    signal,
  );

  host.replaceChildren(element);
  if (start.query) bar.restore(start.query);
  query = start.query;
  draw(false);
  sync({ keys: new Set(), from: "status" });
  scroll.scrollTop = start.scroll;
  if (start.focus) {
    const row = content.querySelector<HTMLElement>(`[data-key="${CSS.escape(start.focus)}"] .row-control`);
    row?.querySelector<HTMLElement>("input, button:not([tabindex='-1'])")?.focus();
  }

  for (const area of areas) area.start?.(app, signal);

  return {
    toast: messages.show,
    sync,
    place: () => ({
      page,
      query,
      focus: document.activeElement?.closest<HTMLElement>("[data-key]")?.dataset.key,
      scroll: scroll.scrollTop,
    }),
    close: () => {
      view?.close?.();
      resized.disconnect();
      stop.abort();
    },
  };
}
