// "This PC" on the Play page: the hardware, what the GPU check found, and the page file.
import type { App } from "../../app.ts";
import { button } from "../../controls/button.ts";
import { setTip } from "../../controls/tooltip.ts";
import { h } from "../../dom.ts";
import { icon } from "../../icons/index.ts";
import { chip, item, panel } from "../../pages/parts.ts";
import type { View } from "../../pages/row.ts";
import { say, t } from "../../state/i18n.ts";
import type { ShaderHeap } from "../fixes/facts.ts";
import { heapState } from "../fixes/texts.ts";
import type { Hardware, Rebar } from "./facts.ts";
import { openPageFile } from "./pagefile.ts";
import { looks, openRebar, readings } from "./rebar.ts";

/** NVIDIA's shader heap, which the Fixes page can set. Accented while that page offers to. */
export function heapChip(heap: ShaderHeap | undefined): HTMLElement[] {
  if (!heap || heap.state === "unknown") return [];
  const element = chip(t("fixes.heapChip", heapState(heap)), heap.acts.includes("set") ? "accent" : "plain");
  setTip(element, `${t("nav.Fixes")} → ${t("fixes.heapTitle")}`);
  return [element];
}

function chips({ generation, vramGb, classicVramGb, ramGb, ramNotice, threads }: Hardware, heap: ShaderHeap | undefined): HTMLElement[] {
  return [
    chip(generation),
    chip(vramGb && !classicVramGb ? t("hardware.vram", vramGb) : t("ui.vramUnknown")),
    ...(ramGb ? [chip(t("hardware.ram", ramGb))] : []),
    ...(ramNotice ? [chip(t(ramNotice), "accent")] : []),
    chip(t("ui.threads", threads)),
    ...heapChip(heap),
  ];
}

/** New-RebarButton and Update-RebarDisplay. */
function rebarButton(app: App): View {
  const glyph = h("span", { class: "item-icon" });
  const label = h("span", { class: "item-title" });
  const uploads = h("span", { class: "item-about" });
  const notice = h("span", { class: "item-about hardware-warn" });
  const text = h("span", { class: "item-text" }, label, uploads, notice);
  const more = h("span", { class: "hardware-more" }, t("rebar.details"), icon("E76C", 12));
  const element = h("button", { class: "hardware-rebar", attrs: { type: "button" }, onclick: () => shown && void openRebar(app, shown) }, glyph, text, more);
  let shown: Rebar | undefined;
  let drawn: Rebar | undefined | null = null;

  return {
    element,
    sync() {
      shown = app.facts.known.rebar;
      if (shown === drawn) return;
      drawn = shown;
      const { tone, sign } = looks(shown);
      glyph.className = `item-icon ${tone}`;
      glyph.replaceChildren(icon(sign, 18));
      uploads.classList.toggle("hardware-warn", Boolean(shown?.uploadsWarn));
      element.disabled = !shown;
      label.textContent = shown ? say(shown.label) : t("hardware.checking");
      uploads.textContent = shown ? say(shown.uploads) : t("hardware.checkingUploads");
      notice.textContent = shown?.notice.map(say).join("\n") ?? "";
      notice.hidden = !notice.textContent;
      const alert = shown?.notice.length ? ` ${shown.notice.map(say).join(" ")}.` : "";
      element.setAttribute("aria-label", shown ? t("hardware.openDetails", say(shown.label), say(shown.uploads), alert) : t("hardware.checking"));
      setTip(element, shown && readings(shown).join("\n"));
    },
  };
}

/** Set-Pagefile32's entry of the quick setup. */
export function pageFileItem(app: App): HTMLElement {
  return item({ glyph: "EDA2", title: t("ui.pageTitle"), text: t("ui.pageDesc"), end: [button({ text: t("ui.pageBtn"), click: () => void openPageFile(app) })] });
}

/** The card for this PC. The Play page places it. */
export function hardwareCard(app: App): View {
  const gpu = h("span", { class: "hardware-gpu" });
  const cpu = h("span");
  const list = h("div", { class: "hardware-chips" });
  const rebar = rebarButton(app);
  const head = item({ glyph: "E7F4", title: gpu, text: cpu, tone: "accent" });
  let drawn: Hardware | undefined;
  let drawnHeap: ShaderHeap | undefined;

  const sync = () => {
    rebar.sync();
    const { hardware, shaderHeap } = app.facts.known;
    if (!hardware || (hardware === drawn && shaderHeap === drawnHeap)) return;
    [drawn, drawnHeap] = [hardware, shaderHeap];
    gpu.textContent = hardware.gpu || t("ui.gpuUnknown");
    cpu.textContent = hardware.cpu;
    list.replaceChildren(...chips(hardware, shaderHeap));
  };
  sync();
  return { element: panel(t("hardware.thisPc"), h("div", { class: "hardware-card" }, head, list, rebar.element, pageFileItem(app))), sync };
}
