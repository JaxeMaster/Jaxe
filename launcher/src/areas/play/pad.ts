// What a gamepad's buttons mean: Step-Pad and the Pad class of release/jaxe.ps1, without the window.

export type Direction = "up" | "down" | "left" | "right";
export type Key = Direction | "press" | "back" | "previous" | "next" | "start";

/** Buttons of the "standard" layout, which browsers give every known gamepad. */
const buttons: readonly (readonly [number, Key])[] = [
  [12, "up"],
  [13, "down"],
  [14, "left"],
  [15, "right"],
  [0, "press"],
  [1, "back"],
  [4, "previous"],
  [5, "next"],
  [9, "start"],
];
/** How far the left stick counts as the D-pad, and from where the right one scrolls. */
const STICK = 16000 / 32767;
const SCROLL = 9000 / 32767;
/** Pixels a tick with the stick at its end. */
const FASTEST = 32767 / 900;
/** Milliseconds until a held direction repeats, and between repeats. */
const FIRST = 380;
const AGAIN = 110;

const isDirection = (key: Key): key is Direction => key === "up" || key === "down" || key === "left" || key === "right";

export interface Held {
  keys: ReadonlySet<Key>;
  /** Pixels to scroll. */
  scroll: number;
}

/** What is held on the gamepad in use, the first one. Undefined without one. */
export function held(pads: readonly (Pick<Gamepad, "connected" | "mapping" | "buttons" | "axes"> | null)[]): Held | undefined {
  const pad = pads.find((one) => one?.connected && one.mapping === "standard");
  if (!pad) return;
  const keys = new Set<Key>(buttons.filter(([at]) => pad.buttons[at]?.pressed).map(([, key]) => key));
  const [x = 0, y = 0, , scroll = 0] = pad.axes;
  if (y < -STICK) keys.add("up");
  if (y > STICK) keys.add("down");
  if (x < -STICK) keys.add("left");
  if (x > STICK) keys.add("right");
  return { keys, scroll: Math.abs(scroll) > SCROLL ? scroll * FASTEST : 0 };
}

/** Turns what is held into what to do: a button once, a direction again and again. */
export class Presses {
  #before: ReadonlySet<Key> = new Set();
  #due = new Map<Key, number>();

  /** `front`: the gamepad is for this window now. Otherwise its buttons are only remembered. */
  next(keys: ReadonlySet<Key>, now: number, front: boolean): Key[] {
    const before = this.#before;
    this.#before = keys;
    if (!front) {
      this.#due.clear();
      return [];
    }
    return [...keys].filter((key) => {
      const fresh = !before.has(key);
      if (!isDirection(key)) return fresh;
      // Held since before the window came to the front: that was meant for something else.
      if (!fresh && now < (this.#due.get(key) ?? Infinity)) return false;
      this.#due.set(key, now + (fresh ? FIRST : AGAIN));
      return true;
    });
  }
}

export interface Box {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

/** The nearest of `boxes` to the left or right of `from`, in the same line. */
export function beside(from: Box, boxes: readonly Box[], direction: "left" | "right"): number | undefined {
  const middle = (box: Box) => (box.left + box.right) / 2;
  const away = (box: Box) => (direction === "right" ? box.left - middle(from) : middle(from) - box.right);
  const near = boxes.map((box, at) => ({ at, box })).filter(({ box }) => box !== from && away(box) > 0 && box.top < from.bottom && box.bottom > from.top);
  return near.sort((a, b) => away(a.box) - away(b.box))[0]?.at;
}
