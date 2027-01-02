/** The zoom for the UI scale setting. Auto follows the window's width in unscaled pixels: 1440 is 100 %. */
export function scaleFor(setting: string, width: number): number {
  const percent = /^(\d+)%$/.exec(setting)?.[1];
  if (percent) return Number(percent) / 100;
  const steps = Math.round(width / 1440 / 0.05);
  return Math.min(1.25, Math.max(0.9, Number((steps * 0.05).toFixed(2))));
}
