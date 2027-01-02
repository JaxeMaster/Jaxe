import { pageScale } from "../dom.ts";

/** Room to leave to the window's edges. */
const EDGE = 8;

/**
 * Puts a fixed popup `gap` below `anchor`, or above it when there is more room, and keeps it inside the window. It
 * becomes no higher than `tallest` and than the room it has. `anchor` is in window pixels, as from
 * getBoundingClientRect.
 */
export function place(popup: HTMLElement, anchor: { left: number; top: number; bottom: number }, gap: number, tallest = Infinity): void {
  const scale = pageScale();
  const [width, height] = [innerWidth / scale, innerHeight / scale];
  const [left, top, bottom] = [anchor.left / scale, anchor.top / scale, anchor.bottom / scale];
  popup.style.maxHeight = "";
  const wanted = Math.min(popup.offsetHeight, tallest);
  const below = height - bottom - gap - EDGE;
  const above = top - gap - EDGE;
  const up = wanted > below && above > below;
  const high = Math.min(wanted, Math.max(60, up ? above : below));
  popup.style.maxHeight = `${high}px`;
  popup.style.left = `${Math.max(EDGE, Math.min(left, width - popup.offsetWidth - EDGE))}px`;
  popup.style.top = `${up ? top - gap - high : bottom + gap}px`;
}
