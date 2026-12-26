import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { afterEach, test } from "node:test";
import { allCards, searchEntries } from "../src/state/entries.ts";
import { setLanguage } from "../src/state/i18n.ts";
import { rows } from "../src/state/schema.ts";
import { near, normalize, searcher } from "../src/state/search.ts";

const find = (query) => searcher(searchEntries(allCards()))(query);
afterEach(() => setLanguage("English"));

test("every setting is found by its own name", () => {
  const search = searcher(searchEntries(allCards()));
  for (const { id, name } of searchEntries(allCards())) assert.ok(search(name).includes(id), name);
  assert.deepEqual(search("  "), []);
});

test("every typed word has to match, in the name, the help or the section", () => {
  assert.ok(find("vsync").includes("VSync"), "without the hyphen");
  assert.ok(find("overlay start").includes("Overlay"));
  assert.deepEqual(find("overlay zebra"), []);
  const wide = find("frame");
  const narrow = find("frame generation");
  assert.ok(narrow.length < wide.length && narrow.every((id) => wide.includes(id)));
});

test("words of the PowerShell launcher's search that are in no text still work", () => {
  assert.ok(find("starburst").includes("LensEffects"));
  assert.ok(find("dlss5").includes("AmdNrQuickNr"));
});

test("tools and fixes are found with the settings, each page in the order of its best hit", async () => {
  const { foundByPage } = await import("../src/state/entries.ts");
  const hits = find("shader");
  assert.ok(hits.some((id) => rows.has(id)) && hits.some((id) => id.startsWith("Tools/")) && hits.some((id) => id.startsWith("Fixes/")));
  const pages = foundByPage(hits, allCards());
  // System has the settings that are named after shaders, so it is the first page, not the first in the sidebar.
  assert.equal(pages[0].page.key, "System");
  assert.equal(pages[0].rows[0].key, hits[0]);
  assert.deepEqual(pages.flatMap(({ rows: own, cards }) => [...own.map(({ key }) => key), ...cards.map(({ id }) => id)]).sort(), [...hits].sort(), "every hit has its place");
  for (const { rows: own, cards } of pages) {
    const places = [own.map(({ key }) => hits.indexOf(key)), cards.map(({ id }) => hits.indexOf(id))];
    for (const list of places) assert.deepEqual(list, list.toSorted((a, b) => a - b));
  }
  const best = pages.map(({ rows: own, cards }) => Math.min(...own.map(({ key }) => hits.indexOf(key)), ...cards.map(({ id }) => hits.indexOf(id))));
  assert.deepEqual(best, best.toSorted((a, b) => a - b));
});

test("a page's cards stand above its rows when one of them is the best hit, and a card that is not there is left out", async () => {
  const { foundByPage } = await import("../src/state/entries.ts");
  const hits = find("JAXE_VSYNC");
  const [system] = foundByPage(hits, allCards());
  assert.deepEqual([system.page.key, system.cardsFirst, system.cards[0].id], ["System", true, "Switches/JAXE_VSYNC"]);
  const [graphics] = foundByPage(hits, allCards(), ({ page }) => page !== "System");
  assert.deepEqual([graphics.page.key, graphics.cardsFirst, graphics.rows[0].key], ["Graphics", false, "VSync"]);
  assert.deepEqual(foundByPage([], allCards()), []);
});

test("one typo is forgiven, but only when nothing matches as typed", () => {
  assert.ok(find("resolutoin").includes("Resolution"));
  assert.ok(near("resoltion", "resolution") && near("resolutiom", "resolution"));
  assert.ok(!near("fsr", "fsx") && !near("1440p", "1080p") && !near("window", "winter"));
});

test("the search is in the language of the window, with or without accents", async () => {
  await setLanguage("Deutsch");
  const german = searchEntries(allCards()).find(({ name }) => /[äöü]/.test(name));
  assert.ok(german);
  assert.ok(find(german.name).includes(german.id));
  assert.ok(find(normalize(german.name)).includes(german.id));
});

// What the search did not find or put far down before it ranked its hits. Each of these failed then.
test("RT finds the ray-traced shadows first and no word that only has the letters in it", () => {
  const hits = find("RT");
  assert.deepEqual(hits.slice(0, 2), ["D_rt_directional_shadows", "D_rt_dynamic_shadows"]);
  assert.ok(hits.length < 20, `${hits.length} hits`);
  assert.ok(!hits.includes("VSync") && !hits.includes("Console"), "not for 'vertical' or 'start'");
  assert.equal(find("rt").join(), hits.join(), "in any case");
});

test("AF finds the texture filtering first, not the field of view", () => {
  const hits = find("AF");
  assert.equal(hits[0], "Anisotropy");
  assert.deepEqual(hits, ["Anisotropy"]);
});

test("fps and frame limit find the frame rate cap first", () => {
  assert.equal(find("fps")[0], "FrameRate");
  assert.equal(find("frame limit")[0], "FrameRate");
  assert.equal(find("FPS limit")[0], "FrameRate");
});

test("ray tracing finds the settings that are named RT", () => {
  const hits = find("ray tracing");
  assert.deepEqual(hits.slice(0, 2), ["D_rt_directional_shadows", "D_rt_dynamic_shadows"]);
  assert.ok(hits.includes("AmdNrRtgi"));
  assert.equal(find("raytracing")[0], "D_rt_directional_shadows");
});

test("a setting is found by the label of a choice", () => {
  assert.equal(find("uncapped")[0], "FrameRate");
  assert.equal(find("borderless")[0], "Window");
  assert.equal(find("1440p")[0], "Resolution");
  const choices = searchEntries(allCards()).flatMap((entry) => entry.choices ?? []);
  assert.ok(choices.includes("Uncapped") && !choices.includes("Off") && !choices.includes("Auto"), "but not by a choice that most settings have");
});

test("a setting is found by its key in jaxe.ini", () => {
  assert.equal(find("D_lod_scale")[0], "D_lod_scale");
  assert.equal(find("d_lod_scale")[0], "D_lod_scale");
  assert.equal(find("PauseFps")[0], "PauseFps");
  assert.equal(find("pause fps")[0], "PauseFps");
  for (const key of rows.keys()) assert.equal(find(key)[0], key, key);
});

test("a switch is found by its name: its row of the guide, and the setting that sets it", () => {
  assert.equal(find("JAXE_RT_FAST_TRACE")[0], "Switches/JAXE_RT_FAST_TRACE");
  assert.equal(find("rt fast trace")[0], "Switches/JAXE_RT_FAST_TRACE");
  assert.deepEqual(find("JAXE_VSYNC").slice(0, 2), ["Switches/JAXE_VSYNC", "VSync"]);
  assert.equal(find("JAXE_FRAME_WARP_STRENGTH")[0], "FwStrength", "one the guide does not list");
  assert.ok(find("frame-rate cap uncapped").includes("Switches/JAXE_FRAME_RATE"), "and by what the guide says about it");
});

test("the card of the assistants is found by its name, by an assistant and by mcp, in both languages", async () => {
  for (const [language, own] of [["English", ["AI assistants", "add it by hand"]], ["Deutsch", ["KI-Assistenten"]]]) {
    await setLanguage(language);
    for (const query of ["mcp", "Claude Code", "codex", ...own]) assert.equal(find(query)[0], "System/assistants", query);
  }
  await setLanguage("English");
  assert.equal(find("mcp server")[0], "System/assistants");
  assert.ok(!find("RT").includes("System/assistants"));
  assert.equal(find("server")[0], "Multiplayer", "not what only mentions one");
});

test("the card of NVIDIA's shader heap is found by its name and by the crash it is for", async () => {
  assert.equal(find("shader heap")[0], "Fixes/shaderHeap");
  assert.ok(find("nvidia").includes("Fixes/shaderHeap") && find("device removed").includes("Fixes/shaderHeap"));
  assert.ok(!find("cache").includes("Fixes/shaderHeap"));
  const results = readFileSync(new URL("../src/pages/results.ts", import.meta.url), "utf8");
  assert.match(results, /if \(shaderHeap\) listed\.add\("Fixes\/shaderHeap"\)/, "only where it is shown");
});

test("the cards of the Play page are found", async () => {
  assert.equal(find("game folder")[0], "Play/folder");
  assert.equal(find("auto tune")[0], "Play/quick");
  assert.equal(find("saved setups")[0], "Play/setups");
  assert.equal(find("last session")[0], "Play/session");
  assert.ok(find("page file").includes("Play/hardware"));
  assert.ok(find("RX 7000").includes("Play/profiles"));
  // Each has its texts in both languages, not the name of a text that is gone.
  for (const language of ["English", "Deutsch"]) {
    await setLanguage(language);
    for (const { page, name, text } of allCards()) if (page === "Play") assert.doesNotMatch(`${name} ${text}`, /\b(play|ui|sec|hardware|slot)\.\w/, name);
  }
  await setLanguage("English");
  // Each has something to show in the results.
  const results = readFileSync(new URL("../src/pages/results.ts", import.meta.url), "utf8");
  for (const { id } of allCards()) if (/^(Play|System)\//.test(id)) assert.ok(results.includes(`"${id}":`), id);
});

test("the best hit is first: the name before the help, a whole word before a part, the start of the name before its middle", () => {
  const names = new Map(searchEntries(allCards()).map(({ id, name }) => [id, normalize(name)]));
  const named = (hits, word) => hits.map((id) => names.get(id).split(" ").includes(word));
  // Name before help: once a hit has the word only in its help, no later one has it in its name.
  for (const word of ["shader", "overlay", "shadows", "resolution"]) {
    // A switch of the guide is behind on purpose, see below.
    const inName = named(find(word).filter((id) => !id.startsWith("Switches/")), word);
    assert.ok(inName[0], word);
    assert.ok(inName.lastIndexOf(true) < inName.indexOf(false) || !inName.includes(false), word);
  }
  // A whole word before a part of one.
  const shadow = find("shadow");
  assert.ok(shadow.indexOf("ShadowDistance") < shadow.indexOf("D_rt_directional_shadows"), "the word itself before its plural");
  // The start of the name before its middle.
  const frame = find("frame");
  assert.ok(frame.indexOf("FrameGen") < frame.indexOf("FsrFgPacing") && frame.indexOf("FrameRate") < frame.indexOf("AmdNrFgPacing"));
  assert.equal(find("gen")[0], "FrameGen", "the start of a word, typed so far");
});

test("a switch of the guide comes after a setting or a tool that is as good a hit", async () => {
  const first = (query) => find(query).findIndex((id) => id.startsWith("Switches/"));
  assert.ok(find("shadow").indexOf("D_rt_directional_shadows") < first("shadow"));
  assert.equal(find("vsync")[0], "VSync");
  assert.equal(find("hdr")[0], "Hdr");
  assert.equal(find("JAXE_HDR")[0], "Switches/JAXE_HDR", "but not when it is named");
  await setLanguage("Deutsch");
  for (const query of ["update", "cap", "overlay"]) assert.ok(first(query) > 0, query);
  assert.equal(find("cap")[0], "FrameRate");
});

test("in the help, the end of one word and the start of the next are not a word", () => {
  assert.ok(find("inp").includes("AntiLag"), "'input lag'");
  assert.ok(find("inp").length < 16, `${find("inp").length} hits, not every "in p..."`);
  assert.deepEqual(find("tot"), [], "'to the'");
  assert.ok(find("ont").length < 4, "'on the'");
  assert.ok(!find("theme").includes("Switches/JAXE_OPT_FENCE_WAIT"), "'the memory'");
  assert.ok(!find("gi").includes("Switches/JAXE_DSTORAGE_CACHE_GB"), "'GiB'");
  assert.ok(find("vsyn").includes("VSync") && find("antil").includes("AntiLag"), "but in a name they are");
});

test("an abbreviation is found while it is typed", () => {
  assert.equal(find("fp")[0], "FrameRate");
  assert.equal(find("anisotr")[0], "Anisotropy");
  assert.equal(find("hardware")[0], "Play/hardware");
});

test("short words stand at the start of a word, longer ones anywhere in one", () => {
  assert.ok(find("LOD").includes("D_lod_scale") && find("LOD").length < 6);
  assert.equal(find("FG")[0], "FrameGen");
  assert.ok(!find("fg").includes("Fixes/reticle9000"));
  assert.ok(find("sync").includes("VSync") && find("tropy").includes("Anisotropy"));
  assert.deepEqual(find("zz"), []);
});

test("nothing got worse: a full name is first, a typo still finds, an empty box finds nothing", () => {
  const entries = searchEntries(allCards());
  const search = searcher(entries);
  const names = new Map(entries.map(({ id, name }) => [id, name]));
  for (const { name } of entries) assert.equal(names.get(search(name)[0]), name, name);
  assert.equal(find("resolutoin")[0], "Resolution");
  assert.equal(find("anisotopy")[0], "Anisotropy", "also in the key");
  assert.equal(find("frame genration")[0], "FrameGen");
  for (const nothing of ["", " ", "-", "?!"]) assert.deepEqual(find(nothing), []);
});

test("the search ranks the same in German", async () => {
  await setLanguage("Deutsch");
  assert.deepEqual(find("RT").slice(0, 2), ["D_rt_directional_shadows", "D_rt_dynamic_shadows"]);
  assert.ok(find("RT").length < 20);
  assert.equal(find("AF")[0], "Anisotropy");
  for (const query of ["fps", "FPS-Limit", "fps limit", "frame limit", "uncapped", "Bildrate"]) assert.equal(find(query)[0], "FrameRate", query);
  assert.deepEqual(find("ray tracing").slice(0, 2), ["D_rt_directional_shadows", "D_rt_dynamic_shadows"]);
  assert.equal(find("D_lod_scale")[0], "D_lod_scale");
  assert.equal(find("JAXE_RT_FAST_TRACE")[0], "Switches/JAXE_RT_FAST_TRACE");
  assert.equal(find("Spielordner")[0], "Play/folder");
  assert.equal(find("Auflösung")[0], "Resolution");
  assert.equal(find("auflosung")[0], "Resolution");
  assert.equal(find("Auflösnug")[0], "Resolution", "a typo");
  assert.ok(!find("lod").some((id) => id.startsWith("Tools/")), "not 'Mod löschen'");
});

test("a language without spaces is searched by any part of its words", async () => {
  for (const language of ["日本語", "简体中文", "한국어"]) {
    await setLanguage(language);
    const entries = searchEntries(allCards());
    const search = searcher(entries);
    const run = /[\p{sc=Han}\p{sc=Katakana}\p{sc=Hangul}]{3,}/u;
    const own = entries.filter(({ name }) => run.test(name));
    assert.ok(own.length > 10, `${language}: ${own.length}`);
    for (const { id, name } of own) {
      const part = run.exec(name)[0].slice(1, 3);
      assert.ok(search(part).includes(id), `${part} of ${name}`);
    }
  }
});

test("the other names and the switches belong to something that is there", async () => {
  const { otherNames, switchesOf, switchNames } = await import("../src/state/entries.ts");
  const ids = new Set(searchEntries(allCards()).map(({ id }) => id));
  for (const id of Object.keys(otherNames)) assert.ok(ids.has(id), id);
  // Where the launcher makes the switches of a start from the settings. The tests there are in files of their own.
  const rust = ["launch/", "neural/", "start/"]
    .flatMap((part) => {
      const folder = new URL(`../src-tauri/src/${part}`, import.meta.url);
      return readdirSync(folder, { recursive: true })
        .filter((name) => name.endsWith(".rs") && !/(^|[\\/])(tests?|parity)([\\/.]|$)/.test(name))
        .map((name) => readFileSync(new URL(name, folder), "utf8"));
    })
    .join("\n");
  for (const [key, names] of Object.entries(switchesOf)) {
    assert.ok(rows.has(key), key);
    for (const name of names.split(" ")) assert.ok(rust.includes(`"${name}"`), `${key}: the launcher sets no ${name}`);
  }
  // A few of them as the code has them, so that a mix-up shows.
  const pairs = { VSync: "JAXE_VSYNC", DepthOfField: "JAXE_DOF", SpeckleFilter: "JAXE_MOTION_DENOISE", Overlay: "JAXE_PERF_OVERLAY", FwStrength: "JAXE_FRAME_WARP_STRENGTH", Ultimate: "JAXE_OWNED_ADDONS", AntiLag: "JAXE_ANTILAG2", Window: "JAXE_DISPLAY_MODE JAXE_BORDERLESS_SHORT JAXE_NO_TEARING" };
  for (const [key, names] of Object.entries(pairs)) assert.equal(switchesOf[key], names, key);
  assert.equal(new Set(switchNames).size, switchNames.length);
});

test("a search is fast enough for every key press", () => {
  const search = searcher(searchEntries(allCards()));
  const typed = ["RT", "frame limit", "ray tracing", "JAXE_RT_FAST_TRACE", "resolutoin", "shader", "e"].flatMap((query) => [...query].map((_, at) => query.slice(0, at + 1)));
  for (const query of typed) search(query);
  const start = performance.now();
  for (const query of typed) search(query);
  const each = (performance.now() - start) / typed.length;
  // About 0.05 ms here. The limit is far off, for a slow or busy machine; a search that reads too much is slower still.
  assert.ok(each < 2, `${each.toFixed(3)} ms`);
});
