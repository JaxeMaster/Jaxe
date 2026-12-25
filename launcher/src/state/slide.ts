// Where a slider stands: New-SliderControl and Set-SliderState in release/launcher/settings-rows.ps1. A slider whose
// setting can follow the profile has a button for that beside the track. Meanwhile the thumb stands at the profile's own
// value, or at its last place when that is not known.
import { PROFILE } from "./profile.ts";

/** The last places, for as long as the window is open: a page builds its rows again each time it is shown. */
const places = new Map<string, number>();

export interface Slide {
  /** What is on the track. */
  steps: readonly string[];
  /** Whether it can follow the profile. */
  follows: boolean;
  /** The step the thumb is at. */
  at(): number;
  /** `profile`: the step the profile stands for. */
  show(value: string, profile?: string): void;
  /** What a click on the button sets. */
  toggled(): string;
  /** What touching the track sets, before the thumb moves. */
  touched(): string | undefined;
}

export function slide(key: string, choices: readonly string[]): Slide {
  const steps = choices.filter((choice) => choice !== PROFILE);
  let value = "";
  let own = -1;
  const last = () => places.get(key) ?? (own >= 0 ? own : key === "D_exposure" ? Math.max(0, steps.indexOf("0.0")) : 0);
  const at = () => (value === PROFILE && own >= 0 ? own : last());
  return {
    steps,
    follows: steps.length < choices.length,
    at,
    show: (next, profile) => {
      value = next;
      own = profile === undefined ? -1 : steps.indexOf(profile);
      // The game's own flare is the full one, so that is where the thumb stands without a number.
      const place = steps.indexOf(next === PROFILE && key === "D_lens_flare_intensity" ? "1.0" : next);
      if (place >= 0) places.set(key, place);
    },
    toggled: () => (value === PROFILE ? steps[last()]! : PROFILE),
    touched: () => (value === PROFILE ? steps[at()] : undefined),
  };
}
