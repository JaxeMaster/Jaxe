import { schema } from "../state/schema.ts";

const named = (name: string) => schema.themes.find((theme) => theme.name.toLowerCase() === name.toLowerCase());

/** The theme with this name, Red for an unknown one. */
export const themeOf = (name: string) => named(name) ?? named("Red")!;

/** Puts a theme's colours into the CSS variables --bg, --accent and so on. styles/theme.css derives the others. */
export function applyTheme(name: string): void {
  const { style } = document.documentElement;
  for (const [role, color] of Object.entries(themeOf(name).colors)) style.setProperty(`--${role.toLowerCase()}`, color);
}
