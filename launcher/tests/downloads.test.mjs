// The dialog that downloads the packages of AMD-NR, with what it needs of a document.
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { t } from "../src/state/i18n.ts";

// Only Vite can load the icons, and the dialog itself is not what this is about.
const stubs = { "/icons/index.ts": "export const icon = () => null", "/controls/dialog.ts": "export const openDialog = (dialog) => new Promise((close) => globalThis.opened({ ...dialog, close }))" };
registerHooks({
  resolve(name, context, next) {
    const stub = Object.keys(stubs).find((end) => name.endsWith(end));
    return stub ? { url: `data:text/javascript,${stubs[stub]}`, shortCircuit: true } : next(name, context);
  },
});

class Element extends EventTarget {
  children = [];
  dataset = {};
  setAttribute() {}
  removeAttribute() {}
  append(...children) {
    this.children.push(...children);
  }
  replaceChildren(...children) {
    this.children = children;
  }
  contains() {
    return false;
  }
  closest() {
    return null;
  }
}

/** Opens the dialog, presses "Download All Needed" and says what its line then has. `broken`: what cannot be had. */
async function downloadAll(installed, broken) {
  const packages = Object.fromEntries(["suite", "mochi", "launcher", "xess", "anr"].map((id) => [id, { installed: installed.includes(id), version: "", newest: "1" }]));
  const app = {
    jobs: { subscribe: () => () => {} },
    facts: { known: { neural: packages }, subscribe: () => () => {} },
    run: async () => {},
    // As the backend does it: one that fails does not end the others.
    job: async (name) => {
      assert.equal(name, "neural.needed");
      const wanted = ["suite", "mochi", "xess"].filter((id) => !packages[id].installed);
      for (const id of wanted) packages[id].installed = !broken.includes(id);
      return !wanted.some((id) => broken.includes(id));
    },
  };
  globalThis.document = { createElement: () => new Element(), activeElement: null };
  const opening = new Promise((opened) => (globalThis.opened = opened));
  const { openDownloads } = await import("../src/areas/neural/downloads.ts");
  const closed = openDownloads(app, "");
  const { body, buttons, close } = await opening;
  buttons[0].click();
  await new Promise(setImmediate);
  close();
  await closed;
  delete globalThis.document;
  delete globalThis.opened;
  return body.children[1].children[0].textContent;
}

test("the package that failed is named, not the first one that was missing", async () => {
  assert.equal(await downloadAll([], ["mochi"]), t("nr.dlFail", "mochi"));
  assert.equal(await downloadAll(["mochi"], ["suite", "xess"]), t("nr.dlFail", "suite, xess"));
  assert.equal(await downloadAll([], []), t("nr.dlAllReady"));
  assert.equal(await downloadAll(["suite", "mochi", "xess"], []), t("nr.dlAllReady"));
});
