// The launcher as an MCP server for coding assistants. The Rust side is src-tauri/src/mcp.
import type { Area } from "../area.ts";
import { assistantsCard } from "./card.ts";
import type {} from "./facts.ts";

export const area: Area = { below: { "System/Launcher": [assistantsCard] } };
