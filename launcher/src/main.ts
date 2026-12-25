import "./styles/index.css";
import { leaveEditor } from "./areas/themes/editor.ts";
import { showTheme, startLook } from "./areas/themes/look.ts";
import { connect, type Boot, type Frame } from "./bridge/index.ts";
import { ask } from "./controls/dialog.ts";
import { startTooltips } from "./controls/tooltip.ts";
import { openShell, type Place, type Shell } from "./shell/shell.ts";
import { languageCode, languageTag, setLanguage, t } from "./state/i18n.ts";
import { FactStore } from "./state/facts.ts";
import { Jobs } from "./state/jobs.ts";
import { rows } from "./state/schema.ts";
import { Settings, type Snapshot, type Update } from "./state/settings.ts";
import { scaleFor } from "./theme/scale.ts";
import { applyTheme } from "./theme/theme.ts";

const host = document.getElementById("app")!;

/** Follows the UI scale setting, and the window's width when it is on Auto. */
function startScale(frame: Frame, setting: () => string): () => void {
  let now = 1;
  const update = async () => {
    const wanted = scaleFor(setting(), await frame.width());
    if (wanted === now) return;
    now = wanted;
    frame.zoom(wanted);
  };
  addEventListener("resize", () => void update());
  void update();
  return () => void update();
}

/** Names settings another program changed, so a value that moves by itself is not a surprise. */
function outsideNotice(keys: ReadonlySet<string>): string | undefined {
  const names = [...keys].map((key) => (key === "Ultrawide" ? "Resolution" : key)).filter((key) => rows.has(key));
  const unique = [...new Set(names)].map((key) => t(`lbl.${key}`));
  if (!unique.length) return;
  return unique.length > 3 ? t("app.outsideMany", unique.length) : t("app.outside", unique.join(", "));
}

async function start(): Promise<void> {
  const { bridge, frame } = await connect();
  // Changes that arrive before the window is built wait here.
  let receive: (snapshot: Snapshot) => void = (snapshot) => (early = snapshot);
  let early: Snapshot | undefined;
  await bridge.onSettings((snapshot) => receive(snapshot));
  const facts = new FactStore({});
  await bridge.onFact((name, value) => facts.receive(name, value));
  const jobs = new Jobs();
  await bridge.onJob((news) => jobs.receive(news));

  let boot: Boot;
  try {
    boot = await bridge.boot();
  } catch (error) {
    console.error(error);
    applyTheme("Red", "redline");
    host.textContent = t("app.bootFailed");
    host.className = "boot-failed";
    return;
  }

  for (const [name, value] of Object.entries(boot.facts)) if (!(name in facts.known)) facts.receive(name, value);
  const settings = new Settings(boot.settings, bridge.save);
  const value = (key: string) => settings.values[key] ?? "";
  startLook(facts, () => value("Theme"));
  await setLanguage(value("Language"));
  document.documentElement.lang = languageTag();
  startTooltips(new AbortController().signal);

  let shell: Shell;
  const open = (place: Place) => openShell(host, { bridge, frame, settings, facts, jobs, version: boot.version, start: place });
  shell = open({ page: "Play", query: "", scroll: 0 });
  const rescale = startScale(frame, () => value("UiScale"));

  async function changed(update: Update): Promise<void> {
    if (update.keys.has("Theme")) showTheme(update.from === "user");
    if (update.keys.has("UiScale")) rescale();
    if (update.keys.has("Language")) {
      const before = languageCode();
      await setLanguage(value("Language"));
      if (languageCode() !== before) {
        document.documentElement.lang = languageTag();
        // Every text changes, so the window is built again at the same place.
        const place = shell.place();
        shell.close();
        shell = open(place);
      }
    }
    shell.sync(update);
    if (update.from === "user" && update.keys.has("Theme")) shell.toast(t("ui.themeSet", value("Theme")), "E790");
    if (update.from === "outside") {
      const notice = outsideNotice(update.keys);
      if (notice) shell.toast(notice, "E895");
    }
    if (settings.error === "refused") shell.toast(t("app.saveRefused"), "E7BA");
  }
  settings.subscribe((update) => void changed(update));
  jobs.subscribe(() => settings.lock(jobs.now?.name.startsWith("start.") ?? false));

  receive = (snapshot) => settings.receive(snapshot);
  if (early) receive(early);

  frame.onClose(async () => {
    if (!(await leaveEditor())) return false;
    if (!(await settings.flush()) && !(await ask(t("app.closeUnsaved")))) return false;
    return !jobs.now || (await ask(t("app.closeWorking")));
  });
}

void start();
