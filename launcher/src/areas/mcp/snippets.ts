import type { Level } from "./facts.ts";

export const kinds = ["claude", "codex", "other"] as const;
export type Kind = (typeof kinds)[number];

export interface Snippet {
  /** The text that says where it goes. */
  label: string;
  text: string;
}

/** Command Prompt or PowerShell would read these as something else, also between quotes. */
const isTyped = (path: string) => !/[$`%"\u201c-\u201e]/.test(path);

/** As the assistants write it themselves: as it is between single quotes, else with escapes. */
const toml = (text: string) => (/['\p{Cc}]/u.test(text) ? JSON.stringify(text) : `'${text}'`);

/** What makes an assistant start this launcher: a command where its program has one, and the entry in its file. */
export function snippets(kind: Kind, program: string, level: Level): Snippet[] {
  const args = ["-Mcp", level];
  // PowerShell takes a bare -- away when the command is a script, as npm's are. In quotes it arrives in both.
  const start = `jaxe "--" "${program}" ${args.join(" ")}`;
  const typed = (command: string): Snippet[] => (isTyped(program) ? [{ label: "mcp.manual.command", text: `${command} ${start}` }] : []);
  const list = `["${args.join('", "')}"]`;
  const json = `{
  "mcpServers": {
    "jaxe": {
      "type": "stdio",
      "command": ${JSON.stringify(program)},
      "args": ${list}
    }
  }
}`;
  switch (kind) {
    case "claude":
      return [...typed("claude mcp add --scope user"), { label: "mcp.manual.claudeFile", text: json }];
    case "codex":
      return [...typed("codex mcp add"), { label: "mcp.manual.codexFile", text: `[mcp_servers.jaxe]\ncommand = ${toml(program)}\nargs = ${list}` }];
    case "other":
      return [
        { label: "mcp.manual.entry", text: json },
        { label: "mcp.manual.program", text: program },
        { label: "mcp.manual.args", text: args.join(" ") },
      ];
  }
}
