// Fluent UI System Icons (MIT, see LICENSE.txt), named after the Segoe glyph the PowerShell launcher uses in the same
// place. Shipping them means the launcher looks the same where the Segoe icon fonts are missing.
const files = import.meta.glob<string>("./*.svg", { eager: true, query: "?raw", import: "default" });

const glyphs: Record<string, string> = {
  E768: "play", E7F4: "desktop", E790: "color", E916: "timer", E950: "developer_board", E7C1: "flag",
  E7FC: "xbox_controller", E74C: "apps_add_in", E713: "settings", E90F: "wrench", E81C: "history", EBE8: "bug",
  E721: "search", E711: "dismiss", E921: "subtract", E922: "maximize", E923: "square_multiple", E8BB: "dismiss",
  E70D: "chevron_down", E76C: "chevron_right", E895: "arrow_sync", E73E: "checkmark", E8FB: "checkmark",
  E7BA: "warning", E777: "arrow_reset", E7A7: "arrow_undo", E765: "keyboard", E8FD: "text_bullet_list", E946: "info",
  E9CE: "question_circle", EA39: "error_circle", E710: "add", E70F: "edit", E77B: "person", E890: "eye",
  E898: "arrow_upload", E8B5: "arrow_import", EDE1: "arrow_export", E945: "flash", E8B7: "folder", EDA2: "hard_drive",
  E728: "star_line_horizontal_3", E7B8: "box", E8E5: "document_arrow_right", E72C: "arrow_clockwise", EC4A: "top_speed",
  E71B: "link", E8C8: "copy", E943: "code", E896: "arrow_download", EC05: "live", E716: "people", E7F8: "laptop",
  E74E: "save", E8A5: "document", ED15: "person_feedback", E8D7: "key", E81D: "target", E767: "speaker_2",
  E91F: "circle_small", E74D: "delete",
  // Fluxer's own logo in its own colours, see FLUXER.txt.
  fluxer: "fluxer",
};

const parsed = new Map<string, SVGElement>();

/** The icon for a Segoe glyph code, in the text colour (Fluxer's logo in its own). Decorative: the text beside it or a label names the thing. */
export function icon(glyph: string, size: number): SVGElement {
  const name = glyphs[glyph] ?? "circle_small";
  let svg = parsed.get(name);
  if (!svg) {
    const document = new DOMParser().parseFromString(files[`./${name}.svg`]!, "image/svg+xml");
    svg = document.documentElement as unknown as SVGElement;
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("class", "icon");
    parsed.set(name, svg);
  }
  const copy = svg.cloneNode(true) as SVGElement;
  copy.setAttribute("width", String(size));
  copy.setAttribute("height", String(size));
  return copy;
}
