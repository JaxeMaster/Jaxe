import type { Client, Level } from "./facts.ts";

/** The level to show: the player's pick, else what is added, else the usual one. */
export function levelOf(clients: readonly Client[], picked: Level | undefined): Level {
  return picked ?? clients.find(({ state, level }) => state === "added" && level)?.level ?? "Settings";
}

export type Act = "add" | "update" | "remove";

/** What the buttons of an assistant do. None where nothing can be done from here. */
export function offers({ state, level }: Client, wanted: Level): Act[] {
  switch (state) {
    case "free":
    case "other":
      return ["add"];
    case "moved":
      return ["update", "remove"];
    case "added":
      return level === wanted ? ["remove"] : ["update", "remove"];
    case "missing":
    case "unreadable":
      return [];
  }
}
