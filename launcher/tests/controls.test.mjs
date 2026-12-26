import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { afterEach, test } from "node:test";
import "./dom.mjs";
import { allKeys, keyOf, keyText, mouseKey, readLetters, wheelKey } from "../src/areas/controls/keys.ts";
import { actionAbout, actionName, actionOf, defaults, fits, groups, isChanged, matches, MOST_KEYS, padButtons, reserved, sensitivityOf, sharedWith, speedOf, speeds, stepsWith, withKey } from "../src/areas/controls/rules.ts";
import { allCards, searchEntries } from "../src/state/entries.ts";
import { has, setLanguage, t } from "../src/state/i18n.ts";
import { searcher } from "../src/state/search.ts";
import { strings } from "../src/strings/index.ts";
import { controls } from "../tools/sync.mjs";

const { locked } = await import("../src/areas/controls/rows.ts");

const rust = (name) => readFileSync(new URL(`../src-tauri/src/controls/${name}`, import.meta.url), "utf8");
const pressed = (code, keyCode = 0) => keyOf({ code, keyCode });
const actions = Object.keys(defaults);

afterEach(async () => {
  await setLanguage("English");
  await readLetters({ getLayoutMap: async () => new Map() });
});

test("a letter is the place of the key, whatever is printed on it", async () => {
  // A German keyboard: the key left of X has a Y on it, and its own number is that of Y.
  assert.equal(pressed("KeyZ", 0x59), "Z");
  assert.equal(await readLetters({ getLayoutMap: async () => new Map([["KeyZ", "y"], ["KeyY", "z"], ["KeyX", "x"], ["Digit1", "1"]]) }), true);
  assert.deepEqual([keyText("Z"), keyText("Y"), keyText("X"), keyText("1")], ["Y", "Z", "X", "1"]);
  assert.equal(await readLetters({ getLayoutMap: async () => new Map([["KeyZ", "y"], ["KeyY", "z"], ["KeyX", "x"]]) }), false);
  await readLetters({ getLayoutMap: () => Promise.reject(new Error("not allowed")) });
  assert.equal(keyText("Z"), "Z");
});

test("the French M and comma have separate positions but both overlap plain M", async () => {
  const comma = pressed("KeyM", 0xbc);
  const m = pressed("Semicolon", 0x4d);
  assert.deepEqual([comma, m], ["M:32", "M:27"]);
  const printed = { "M:32": ",", "M:27": "M" };
  assert.deepEqual([keyText(comma, printed), keyText(m, printed)], [",", "M"]);
  await readLetters({ getLayoutMap: async () => new Map([["KeyM", ","], ["KeyQ", "a"], ["Semicolon", "m"]]) });
  assert.deepEqual([keyText(comma), keyText(m), keyText("Q")], [",", "M", "A"]);
  for (const [one, other] of [[comma, m], [m, comma]]) {
    assert.deepEqual(withKey([one], other, one), [other]);
    assert.deepEqual(withKey([one], other), [one, other]);
    assert.deepEqual(sharedWith(defaults, "Y", one), ["View"]);
    const keys = { ...defaults, View: [one] };
    assert.ok(isChanged(keys, "View"));
    assert.deepEqual(sharedWith(keys, "Y", other), []);
    assert.deepEqual(sharedWith(keys, "Y", "M"), ["View"]);
    assert.deepEqual(sharedWith(keys, "Y", one), ["View"]);
  }
  assert.deepEqual(sharedWith({ ...defaults, View: ["0xBA:27"] }, "Y", m), ["View"]);
  assert.equal(pressed("KeyM", 0x4d), "M");
  assert.equal(pressed("Semicolon", 0xba), "0xBA");
  await readLetters({ getLayoutMap: async () => new Map([["KeyM", "m"], ["Semicolon", ";"]]) });
  assert.deepEqual([keyText(comma, printed), keyText(m, printed)], ["M", ";"]);
});

test("every key can be told apart on keyboards with other places for the letters", async () => {
  const rows = ["qwertyuiop", "asdfghjkl;", "zxcvbnm,./"];
  const codes = rows.map((row) => [...row].map((key) => ({ ";": "Semicolon", ",": "Comma", ".": "Period", "/": "Slash" })[key] ?? `Key${key.toUpperCase()}`));
  const texts = async (...layout) => {
    await readLetters({ getLayoutMap: async () => new Map(layout.flatMap((row, i) => [...row].map((text, j) => [codes[i][j], text]))) });
    assert.equal(new Set(allKeys.map((key) => keyText(key))).size, allKeys.length, layout[0]);
    return (keys) => [...keys].map((key) => keyText(key));
  };
  const colemak = await texts("qwfpgjluy;", "arstdhneio", "zxcvbkm,./");
  assert.deepEqual(colemak("PRQ"), [";", "P", "Q"]);
  // The key with the O acts too, as it is on no letter's place.
  assert.deepEqual(colemak("O"), ["Y / O"]);
  const dvorak = await texts("',.pyfgcrl", "aoeuidhtns", ";qjkxbmwvz");
  assert.deepEqual(dvorak("QXDEWZ"), ["'", "Q", "E", ".", "W", "Z"]);
  const french = await texts("azertyuiop", "qsdfghjklm", "wxcvbn,;:!");
  assert.deepEqual(french("MQZ"), ["M", "A", "W"]);
  assert.deepEqual((await texts(...rows))("MQZ"), ["M", "Q", "Z"]);
  const greek = await texts(";ςερτυθιοπ", "ασδφγηξκλ΄", "ζχψωβνμ,./");
  assert.deepEqual(greek("WSE"), ["Σ / W", "Σ / S", "Ε"]);
  const turkish = await texts("fgğıodrnhp", "uieaütkmly", "jövcçzsb.,");
  assert.equal(new Set(turkish("RS")).size, 2);
});

test("the keys have the names of bindings.ini", () => {
  assert.deepEqual([["Digit7", 55], ["Numpad7", 103], ["F12", 123], ["ShiftRight", 16], ["ControlLeft", 17], ["AltRight", 18], ["Escape", 27], ["NumpadEnter", 13], ["ArrowUp", 38]].map((key) => pressed(...key)), ["7", "Num7", "F12", "Shift", "Ctrl", "Alt", "Esc", "Enter", "Up"]);
  // Without NumLock the keypad has the keys the game then sees.
  assert.deepEqual([pressed("Numpad8", 38), pressed("NumpadDecimal", 46)], ["Up", "Delete"]);
  // Windows' own number where the place says nothing, and none for the Windows key, an input method or F13 without one.
  assert.deepEqual([pressed("BracketLeft", 0xdb), pressed("NumpadAdd", 0x6b), pressed("Semicolon", 0xba)], ["0xDB", "0x6B", "0xBA"]);
  assert.deepEqual([pressed("MetaLeft", 91), pressed("", 0x41), pressed("Quote", 229), pressed("Fn", 0)], [undefined, undefined, undefined, undefined]);
  assert.deepEqual([0, 1, 2, 3, 4, 5].map(mouseKey), ["Mouse1", "Mouse3", "Mouse2", "Mouse4", "Mouse5", undefined]);
  assert.deepEqual([wheelKey(-1), wheelKey(120), wheelKey(0)], ["WheelUp", "WheelDown", undefined]);
});

test("the backend knows every key the window offers", () => {
  const table = /const NAMED[^]*?\];/.exec(rust("keys.rs"))[0];
  const named = new Set([...table.matchAll(/\("(\w+)", /g)].map((m) => m[1]));
  const known = (key) => named.has(key) || /^([A-Z0-9]|Num\d|F([1-9]|1[0-2]))$/.test(key);
  assert.deepEqual(allKeys.filter((key) => !known(key)), []);
  assert.deepEqual([...named].filter((key) => !allKeys.includes(key)), []);
  const numbers = Object.fromEntries([...table.matchAll(/\("(\w+)", (\d+)\)/g)].map((m) => [m[1], Number(m[2])]));
  for (const [name, vk] of Object.entries(numbers).filter(([name]) => !name.startsWith("Mouse"))) assert.equal(keyOf({ code: "x", keyCode: vk }), name);
  assert.equal(new Set(allKeys).size, allKeys.length);
  // Two keys with the same text could not be told apart in the list.
  assert.equal(new Set(allKeys.map((key) => keyText(key))).size, allKeys.length);
});

test("the window and the backend agree on which key fits which action", () => {
  const source = rust("keys.rs");
  const held = [...(/let held = \[([^\]]+)\]/.exec(source)[1]).matchAll(/"(\w+)"/g)].map((m) => m[1]).concat("RightStickMouse");
  const isStick = (action) => /^(Move|Look)/.test(action) || action === "Camera";
  assert.match(source, /starts_with\("Move"\) \|\| control\.starts_with\("Look"\) \|\| control == "Camera"/);
  assert.match(source, /matches!\(vk, 0x5B \| 0x5C \| 0x79\) \|\| stick && \(mouse \|\| wheel\) \|\| held && wheel/);
  for (const action of actions) {
    assert.equal(fits(action, "Mouse1"), !isStick(action), action);
    assert.equal(fits(action, "WheelUp"), !isStick(action) && !held.includes(action), action);
    assert.ok(fits(action, "G") && !fits(action, "F10") && !fits(action, "0x5B"), action);
    assert.ok(defaults[action].every((key) => fits(action, key)), action);
  }
  assert.equal(Number(/const MOST_KEYS: usize = (\d+);/.exec(rust("mod.rs"))[1]), MOST_KEYS);
  const [, least, most] = /RangeInclusive<f32> = ([\d.]+)\.\.=([\d.]+);/.exec(rust("file.rs"));
  for (const speed of speeds) assert.ok(sensitivityOf(speed) >= least - 1e-9 && sensitivityOf(speed) <= Number(most) + 1e-9, speed);
  assert.equal(speedOf(Number(/sensitivity: ([\d.]+),/.exec(rust("file.rs"))[1])), "100%");
});

test("every action has one place on the page and its texts", () => {
  assert.deepEqual(groups.flatMap((group) => group.actions).toSorted(), actions.toSorted());
  assert.deepEqual(actions.filter((action) => !has(`controls.act.${action}`)), []);
  assert.equal(new Set(actions.map(actionName)).size, actions.length);
  assert.deepEqual(padButtons.map(({ id }) => actionOf(id)).filter((action) => !(action in defaults)), []);
  // Texts of an action, a key or a hint that nobody can ask for any more.
  const asked = new Set([...actions.flatMap((action) => [`act.${action}`, `act.${action}.about`]), ...allKeys.map((key) => `key.${key}`), "key.Num", "key.other", ...reserved.map((key) => `reserved.${key}`)]);
  assert.deepEqual(Object.keys(strings).filter((key) => /^controls\.(act|key(?!\.0x)|reserved)\./.test(key) && !asked.has(key.slice("controls.".length))), []);
  assert.deepEqual(reserved.filter((key) => !has(`controls.reserved.${key}`)), []);
});

test("a key is shared only where both actions count, and not when the game does so itself", () => {
  assert.deepEqual(actions.flatMap((action) => defaults[action].flatMap((key) => sharedWith(defaults, action, key))), [], "the standard keys");
  const keys = { ...defaults, B: ["R"], AircraftGear: ["R"] };
  assert.deepEqual(sharedWith(keys, "B", "R").includes("X"), true);
  assert.deepEqual(sharedWith(keys, "X", "R").includes("B"), true);
  // On foot only, and in an aircraft only.
  assert.deepEqual(sharedWith({ ...defaults, OnFootHold: ["P"], AircraftGear: ["P"] }, "OnFootHold", "P"), []);
});

test("a key takes the place of the one it replaces", () => {
  assert.deepEqual(withKey(["A", "B", "C"], "X", "B"), ["A", "X", "C"]);
  assert.deepEqual(withKey(["A"], "X", undefined), ["A", "X"]);
  assert.deepEqual(withKey(["A"], "X", "gone"), ["A", "X"]);
  assert.ok(isChanged({ ...defaults, X: [] }, "X") && !isChanged(defaults, "X"));
});

test("the search finds an action by its name, its help and its keys", () => {
  assert.ok(matches("jump", "A", ["Space"]) && matches("SPACE", "A", ["Space"]) && matches("", "A", []));
  assert.ok(matches("c", "RS", ["C"]));
  assert.ok(!matches("c", "RB", ["Q"]), "one letter is a key, not a part of Cover");
  assert.ok(actionAbout("RS").length > 0 && matches("behind mouse", "RS", ["Middle mouse button"]));
  const found = searcher(searchEntries(allCards()))("weapon wheel");
  assert.ok(found.includes("Controls/LB"), found.join());
});

test("a value set elsewhere has its place on a slider", () => {
  assert.deepEqual(stepsWith(["0%", "25%", "50%"], "33%"), ["0%", "25%", "33%", "50%"]);
  assert.deepEqual(stepsWith(["0%", "25%"], "25%"), ["0%", "25%"]);
});

test("nothing can be changed while the game runs or its file is broken", () => {
  const good = { unreadable: false, problems: [], encoding: false };
  const why = (controls, running = false) => locked({ facts: { known: { controls, game: { running } } } });
  assert.equal(why(good), undefined);
  assert.equal(why(good, true), t("controls.running"));
  assert.equal(why(undefined), t("controls.unreadable"));
  assert.equal(why({ ...good, unreadable: true }), t("controls.unreadable"));
  for (const bad of [{ problems: [{ line: 1, text: "x" }] }, { encoding: true }]) assert.equal(why({ ...good, ...bad }), t("controls.repairFirst"));
});

test("sync.mjs notices when the engine lists its controls in another way", () => {
  assert.equal(controls().controls.length, actions.length);
  const [mnk, padcfg] = ["mnk", "padcfg"].map((name) => readFileSync(new URL(`../../crates/jaxe-hle/src/modules/gameinput/${name}.rs`, import.meta.url), "utf8").replace(/\r?\n/g, "\r\n"));
  assert.deepEqual(controls(mnk, padcfg), controls(), "with the line ends of Windows");
  assert.throws(() => controls("const OTHER: u8 = 1;"), /has no "const CONTROLS/);
  assert.throws(() => controls(undefined, "pub const BUTTONS: [u8; 0] = [\n];"), /in another way now/);
});
