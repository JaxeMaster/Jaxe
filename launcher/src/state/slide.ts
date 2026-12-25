// Where a slider stands: New-SliderControl and Set-SliderState in release/launcher/settings-rows.ps1. A slider whose
// setting can follow the profile has a button for that beside the track, and keeps its last place meanwhile.

const PROFILE = "Profile";

/** The last places, for as long as the window is open: a page builds its rows again each time it is shown. */
const places = new Map<string, number>();

export interface Slide {
  /** What is on the track. */
  steps: readonly string[];
  /** Whether it can follow the profile. */
  follows: boolean;
  /** The step the thumb is at. */
  at(): number;
  show(value: string): void;
  /** What a click on the button sets. */
  toggled(): string;
  /** What touching the track sets, before the thumb moves. */
  touched(): string | undefined;
}

export function slide(key: string, choices: readonly string[]): Slide {
  const steps = choices.filter((choice) => choice !== PROFILE);
  let value = "";
  const at = () => places.get(key) ?? (key === "D_exposure" ? Math.max(0, steps.indexOf("0.0")) : 0);
  return {
    steps,
    follows: steps.length < choices.length,
    at,
    show: (next) => {
      value = next;
      // The game's own flare is the full one, so that is where the thumb stands without a number.
      const place = steps.indexOf(next === PROFILE && key === "D_lens_flare_intensity" ? "1.0" : next);
      if (place >= 0) places.set(key, place);
    },
    toggled: () => (value === PROFILE ? steps[at()]! : PROFILE),
    touched: () => (value === PROFILE ? steps[at()] : undefined),
  };
}
