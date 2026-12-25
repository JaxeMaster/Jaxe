import type { PreviewArea, World } from "../preview.ts";
import type { GameControls } from "./facts.ts";
import { defaults, padButtons } from "./rules.ts";

const standardPad = () => ({ layout: "auto" as const, vibration: 100, deadZone: 0, buttons: padButtons.map(({ id }) => id) });

let now: GameControls = {
  unreadable: false,
  keys: { ...defaults, Y: ["F", "Mouse5"], RB: ["Q", "T"], Focus: ["CapsLock"], LightRT: ["C"] },
  printed: {},
  problems: [],
  encoding: false,
  enabled: true,
  sensitivity: 0.0018,
  invertY: false,
  autoCenter: "auto",
  menuMouse: true,
  pad: { ...standardPad(), vibration: 75 },
};

const change = (world: World, next: Partial<GameControls>) => (world.fact("controls", (now = { ...now, ...next })), null);

export const preview: PreviewArea = {
  facts: { controls: now },
  actions: {
    look: () => null,
    keys: (keys: Record<string, string[]>, world) => change(world, { keys: { ...now.keys, ...keys } }),
    mouse: (input: Partial<GameControls>, world) => change(world, input),
    repair: (_, world) => change(world, { problems: [], encoding: false }),
    reset: (_, world) => change(world, { keys: defaults, problems: [], encoding: false }),
    pad: ({ swap, reset, ...input }: { swap?: [string, string]; reset?: boolean }, world) => {
      const pad = { ...(reset ? standardPad() : now.pad!), ...input };
      if (swap) {
        const [target, source] = [padButtons.findIndex(({ id }) => id === swap[0]), pad.buttons.indexOf(swap[1])];
        pad.buttons = pad.buttons.map((id, i) => (i === target ? swap[1] : i === source ? pad.buttons[target]! : id));
      }
      return change(world, { pad });
    },
  },
};
