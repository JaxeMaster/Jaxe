import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { afterEach, test } from "node:test";
import { clean, giveUp, loginText, longest, problem, shortest } from "../src/areas/reports/rules.ts";
import { allCards } from "../src/state/entries.ts";
import { say, setLanguage } from "../src/state/i18n.ts";
import { Jobs } from "../src/state/jobs.ts";
import { schema } from "../src/state/schema.ts";
import { Element } from "./dom.mjs";
import { sources } from "./sources.mjs";

const { area } = await import("../src/areas/reports/index.ts");
const { account } = await import("../src/shell/account.ts");

afterEach(() => setLanguage("English"));

test("the window lets through exactly the feedback that the backend takes", () => {
  const rust = readFileSync(new URL("../src-tauri/src/reports/mod.rs", import.meta.url), "utf8");
  assert.ok(rust.includes(`= ${shortest}..=${longest};`));
  assert.equal(problem("  nine car  ", false), "Write a few words first.");
  assert.equal(problem("ten chars!", false), undefined);
  assert.equal(clean("a\u0000b\u000b\r\n\tc\u0085 "), "ab\r\n\tc");
  assert.equal(problem(`${"\u0000".repeat(20)}short`, false), "Write a few words first.");
});

test("feedback waits for other work, and the text stays", () => {
  assert.match(problem("It stutters after an hour.", true), /still working/);
});

test("a feedback whose dialog closes is given up, also before its job begins, and nothing else is", () => {
  const started = (id, name) => ({ type: "started", id, name });
  const ended = (id, name) => ({ type: "ended", id, name, outcome: "done", lines: [], text: null });
  const jobs = new Jobs();
  let cancelled = 0;
  const close = () => giveUp("reports.feedback", jobs, () => cancelled++);
  jobs.receive(started(1, "reports.feedback"));
  close()();
  assert.equal(cancelled, 1);
  jobs.receive(ended(1, "reports.feedback"));
  // The settings are still being saved, and something else begins first.
  const settle = close();
  assert.equal(cancelled, 1);
  jobs.receive(started(2, "reports.save"));
  assert.equal(cancelled, 1);
  jobs.receive(ended(2, "reports.save"));
  jobs.receive(started(3, "reports.feedback"));
  assert.equal(cancelled, 2);
  jobs.receive(ended(3, "reports.feedback"));
  // Once that one is over, the next one is none of its business.
  settle();
  jobs.receive(started(4, "reports.feedback"));
  assert.equal(cancelled, 2);
});

/** Opens the feedback dialog. `outcome` is what becomes of a report that is sent. */
function feedback(outcome = async () => true) {
  const jobs = new Jobs();
  const app = { jobs, cancel() {}, job: (name, input) => ((app.asked = { name, input }), outcome()) };
  const button = { focus() {} };
  let dialog;
  Object.assign(Element.prototype, {
    focus() {},
    remove() {},
    showModal() {
      dialog = this;
      this.open = true;
    },
    close() {
      this.open = false;
      this.dispatchEvent(new Event("close"));
    },
    closest: () => ({ querySelector: () => button }),
  });
  document.body = { append() {} };
  const closed = area.tools["Send Feedback"].run(app);
  const press = (i) => dialog.children[2].children[i].dispatchEvent(new Event("click"));
  return {
    app,
    words: dialog.all((element) => element.tag === "textarea")[0],
    send: () => (press(1), new Promise((done) => setTimeout(done))),
    /** By Esc, the cross or the button. */
    close: (how = () => dialog.close()) => (how(), closed),
    cancel: () => (press(0), closed),
    isOpen: () => dialog.open,
  };
}

test("what was written stays until it is sent, however the dialog closes", async () => {
  const text = "It stutters after an hour.";
  let dialog = feedback();
  assert.equal(dialog.words.value, "");
  dialog.words.value = text;
  await dialog.cancel();
  dialog = feedback();
  assert.equal(dialog.words.value, text);
  dialog.words.value = "short";
  await dialog.send();
  assert.ok(dialog.isOpen() && !dialog.app.asked);
  await dialog.close();
  // One that failed and was edited then.
  dialog = feedback(async () => false);
  assert.equal(dialog.words.value, "short");
  dialog.words.value = text;
  await dialog.send();
  assert.equal(dialog.app.asked.input.text, text);
  assert.ok(dialog.isOpen());
  dialog.words.value = `${text} Only in rain.`;
  await dialog.close();
  dialog = feedback();
  assert.equal(dialog.words.value, `${text} Only in rain.`);
  await dialog.send();
  assert.ok(!dialog.isOpen());
  dialog = feedback();
  assert.equal(dialog.words.value, "");
  await dialog.close();
});

test("a report that arrives although its dialog was closed is not kept, but newer words are", async () => {
  const texts = ["It stutters after an hour.", "It stutters after an hour, and more."];
  for (const newer of texts) {
    let arrive;
    let dialog = feedback(() => new Promise((done) => (arrive = done)));
    dialog.words.value = texts[0];
    await dialog.send();
    await dialog.close();
    dialog = feedback();
    assert.equal(dialog.words.value, texts[0]);
    dialog.words.value = newer;
    await dialog.close();
    arrive(true);
    await new Promise((done) => setTimeout(done));
    dialog = feedback();
    assert.equal(dialog.words.value, newer === texts[0] ? "" : newer);
    dialog.words.value = "";
    await dialog.close();
  }
});

test("the login says who is logged in, and an earlier launcher's key is none", () => {
  const tester = (loggedIn, earlier, name) => loginText({ loggedIn, earlier, name });
  assert.equal(loginText(undefined), "Not logged in");
  assert.equal(tester(false, false, "Left#1"), "Not logged in");
  assert.equal(tester(false, true, null), "This PC still uses an earlier tester key");
  assert.equal(tester(true, false, null), "Logged in. The name is not known.");
  assert.equal(tester(true, false, "ExampleTester#1234"), "Logged in with Fluxer as ExampleTester#1234");
});

test("no text is told in the launcher's own words when the old launcher has it, translated", () => {
  const read = (file) => JSON.parse(readFileSync(new URL(file, import.meta.url), "utf8"));
  const plain = (text) => text.replace(/\{(\d+):[^}]*\}/g, "{$1}").replace(/\s+/g, " ").trim();
  const old = Object.values(read("../src/locales/en.json")).map(plain);
  const own = Object.entries(read("../src/strings/reports.json")).filter(([, text]) => plain(text).length > 30);
  assert.ok(own.length > 20);
  assert.deepEqual(own.filter(([, text]) => old.some((other) => other.includes(plain(text)))).map(([key]) => key), []);
});

test("numbers go into the old launcher's texts in every language", async () => {
  for (const { name } of schema.languages) {
    await setLanguage(name);
    const text = say({ key: "msg.commitSample", args: ["12.5", "99.0"] });
    assert.ok(text.includes("12.5") && text.includes("99.0") && !/[{}]/.test(text), `${name}: ${text}`);
  }
});

test("the tester key is a login in the window and keeps its place", () => {
  for (const { name } of schema.languages) {
    setLanguage(name);
    const cards = allCards();
    const at = schema.tools.findIndex((tool) => tool.name === "Tester Key");
    assert.equal(cards[at].id, "Tools/Tester Key");
    assert.equal(cards[at].name, "Tester Login");
    assert.doesNotMatch(cards[at].text, /tester key/i);
  }
  // The window never has the key itself.
  assert.ok(!sources().some((file) => /\bTesterKey\b|jxt_/.test(file)));
});

test("the sidebar names who is logged in with Fluxer, and nobody otherwise", () => {
  const known = {};
  const ran = [];
  let left = 0;
  const entry = account({ facts: { known }, tool: (name) => ran.push(name) }, () => left++);
  const shown = (tester) => {
    known.tester = tester;
    entry.sync();
    return entry.element.hidden ? undefined : [entry.element.text, entry.element.getAttribute("aria-label")];
  };
  assert.equal(shown(undefined), undefined);
  assert.equal(shown({ loggedIn: false, earlier: false, name: null }), undefined);
  assert.deepEqual(shown({ loggedIn: true, earlier: false, name: "Example Tester" }), ["Logged in asExample Tester", "Logged in as Example Tester"]);
  assert.deepEqual(shown({ loggedIn: true, earlier: false, name: null }), ["Logged in as–", "Logged in. The name is not known."]);
  entry.element.dispatchEvent(new Event("click"));
  assert.deepEqual(ran, ["Tester Key"]);
  assert.equal(left, 0);
  document.activeElement = entry.element;
  // A key of an earlier launcher belongs to nobody the window knows, and after a logout the name is gone.
  assert.equal(shown({ loggedIn: false, earlier: true, name: null }), undefined);
  assert.equal(left, 1);
  document.activeElement = undefined;
  assert.equal(shown({ loggedIn: false, earlier: false, name: null }), undefined);
  assert.equal(left, 1);
});
