// Writes what follows from schema/theme.json: schema/theme.schema.json, which gives editors such as Visual Studio Code
// suggestions and checks for a theme's file, and the tables of THEMES.md.
//
//   node tools/themes.mjs           writes the files
//   node tools/themes.mjs --check   only reports files that are out of date (exit code 1)
//
// Run it after a change to schema/theme.json or the texts of its tokens. tests/theme.test.mjs runs the check.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const at = (path) => new URL(`../${path}`, import.meta.url);
const read = (path) => readFileSync(at(path), "utf8").replace(/\r\n/g, "\n");

const { groups } = JSON.parse(read("schema/theme.json"));
const { themes } = JSON.parse(read("schema/settings.json"));
const texts = JSON.parse(read("src/strings/themes.json"));

const label = (token) => texts[`themes.token.${token.id}`];

/** The name of a font: more than quotes and spaces. */
const NAME = "[ \"']*[\\p{Alphabetic}\\p{N}-][\\p{Alphabetic}\\p{N} \"'-]*";
const GRADIENTS = ["linear", "radial", "conic"].flatMap((kind) => [`${kind}-gradient`, `repeating-${kind}-gradient`]);
const anyCase = (word) => word.toLowerCase().replace(/[a-z]/g, (letter) => `[${letter}${letter.toUpperCase()}]`);

/**
 * What the values of a token look like, as src-tauri/src/themes/values.rs judges them. Only what is inside a gradient's
 * brackets and inside a picture is more than a pattern can say.
 */
const kinds = {
  color: () => ({ type: "string", format: "color-hex", pattern: "^#([0-9A-Fa-f]{3}|[0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$" }),
  number: ({ min, max }) => ({ type: "number", minimum: min, maximum: max }),
  choice: ({ choices }) => ({ enum: choices }),
  font: () => ({ type: "string", maxLength: 200, pattern: `^${NAME}(,${NAME})*$` }),
  gradient: () => ({ type: "string", maxLength: 2000, pattern: `^(none|[ \\t\\r\\n]*(${GRADIENTS.map(anyCase).join("|")})\\([A-Za-z0-9#%.,()/+ \\t\\r\\n-]+\\)[ \\t\\r\\n]*)$` }),
  image: () => ({ type: "string", pattern: "^(none|data:image/(png|jpeg|webp|gif);base64,[A-Za-z0-9+/]+={0,2})$" }),
};

function property(token) {
  const value = { description: label(token), ...kinds[token.type](token) };
  return token.default === undefined || token.default === "none" ? value : { ...value, default: token.default };
}

function schemaFile() {
  const names = themes.map(({ name }) => name);
  const entries = groups.map((group) => [
    group.id,
    {
      description: texts[`themes.group.${group.id}`],
      type: "object",
      additionalProperties: false,
      properties: Object.fromEntries(group.tokens.map((token) => [token.id, property(token)])),
    },
  ]);
  const schema = {
    $schema: "http://json-schema.org/draft-07/schema#",
    $id: "https://raw.githubusercontent.com/JaxeMaster/Jaxe/main/launcher/schema/theme.schema.json",
    $comment: "Made by tools/themes.mjs from schema/theme.json. Do not edit.",
    title: "Theme for the jaxe launcher",
    type: "object",
    required: ["name"],
    additionalProperties: false,
    allowComments: true,
    allowTrailingCommas: true,
    properties: {
      $schema: { type: "string" },
      name: { description: "The name the launcher shows.", type: "string", minLength: 1 },
      author: { description: "Who made it.", type: "string" },
      base: {
        description: "The built-in theme it starts from. What the file leaves out comes from there.",
        // The names to suggest, and the other ways to write them that count too.
        anyOf: [{ enum: names }, { type: "string", pattern: `^\\s*(${names.map(anyCase).join("|")})\\s*$` }],
        default: "Red",
      },
      ...Object.fromEntries(entries),
      css: { description: "CSS for everything else. See THEMES.md for the names it can use.", type: "string", maxLength: 256 * 1024 },
    },
  };
  return `${JSON.stringify(schema, null, 2)}\n`;
}

function values(token) {
  switch (token.type) {
    case "color":
      return "colour";
    case "number":
      return `${token.min} to ${token.max}${token.unit ? ` ${token.unit}` : ""}`;
    case "choice":
      return token.choices.map((choice) => `\`${choice}\``).join(", ");
    default:
      return { font: "font names", gradient: "gradient", image: "image" }[token.type];
  }
}

function without(token) {
  if (token.default === "none") return "none";
  if (token.type === "font") return token.default.split(",")[0].replaceAll('"', "");
  if (token.type === "number") return `${token.default}${token.unit ? ` ${token.unit}` : ""}`;
  if (token.default !== undefined) return `\`${token.default}\``;
  if (token.derived) return token.derived === "transparent" ? "none" : "follows other colours";
  return "the base theme's";
}

function tables() {
  return groups
    .map((group) => {
      const rows = group.tokens.map((token) => `| \`${token.id}\` | ${label(token)} | ${values(token)} | ${without(token)} | \`${token.var ?? token.attr ?? "body::after"}\` |`);
      return [`### \`${group.id}\``, "", "| Name | What | Values | Without it | In `css` |", "|---|---|---|---|---|", ...rows].join("\n");
    })
    .join("\n\n");
}

const [BEGIN, END] = ["<!-- made by tools/themes.mjs: begin -->", "<!-- made by tools/themes.mjs: end -->"];

function guide() {
  const text = read("THEMES.md");
  const [from, to] = [text.indexOf(BEGIN), text.indexOf(END)];
  if (from < 0 || to < from) throw new Error(`THEMES.md has no place for the tables: ${BEGIN} ... ${END}`);
  return `${text.slice(0, from + BEGIN.length)}\n\n${tables()}\n\n${text.slice(to)}`;
}

/** The files as they should be, by their path from launcher/. */
export const outputs = () => ({ "schema/theme.schema.json": schemaFile(), "THEMES.md": guide() });

/** The paths of the files that are not as they should be. */
export const outdated = () => Object.entries(outputs()).filter(([path, text]) => !existsSync(at(path)) || read(path) !== text).map(([path]) => path);

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const old = outdated();
  if (process.argv.includes("--check")) {
    for (const path of old) console.log(`out of date: ${path}`);
    process.exitCode = old.length ? 1 : 0;
  } else {
    const all = outputs();
    for (const path of old) writeFileSync(at(path), all[path]);
    console.log(old.length ? `wrote ${old.join(", ")}` : "everything is up to date");
  }
}
