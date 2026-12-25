import type { Text } from "../../state/i18n.ts";
import type { PreviewArea, World } from "../preview.ts";
import type { Client, Level } from "./facts.ts";

const text = (key: string, ...args: string[]): Text => ({ key, args });
const names = { claude: "Claude Code", codex: "Codex" };

const clients: Record<Client["id"], Client> = {
  claude: { id: "claude", state: "added", level: "Settings", file: ".claude.json" },
  codex: { id: "codex", state: "free", level: null, file: "config.toml" },
};

const list = () => ({ clients: Object.values(clients), program: "C:\\Games\\jaxe\\jaxe-launcher.exe" });

function change(world: World, id: Client["id"], state: Client["state"], level: Level | null): void {
  clients[id] = { ...clients[id], state, level };
  world.fact("mcp", list());
}

export const preview: PreviewArea = {
  facts: { mcp: list() },
  actions: {
    look: () => null,
    add: ({ client, level }: { client: Client["id"]; level: Level }, world) =>
      world.job("mcp.add", async (stage) => {
        const { state } = clients[client];
        await stage.pause(300);
        change(world, client, "added", level);
        return state === "free" ? text("mcp.added", names[client]) : text("mcp.updated");
      }),
    remove: ({ client }: { client: Client["id"] }, world) =>
      world.job("mcp.remove", async (stage) => {
        await stage.pause(300);
        change(world, client, "free", null);
        return text("mcp.removed", names[client]);
      }),
    level: ({ level }: { level: Level }, world) =>
      world.job("mcp.level", async (stage) => {
        await stage.pause(300);
        for (const { id, state } of Object.values(clients)) if (state === "added") change(world, id, state, level);
        return text("mcp.updated");
      }),
  },
};
