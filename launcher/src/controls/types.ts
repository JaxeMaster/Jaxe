/** What a settings row holds. It never saves by itself: it reports a pick and is shown what is set. */
export interface Control {
  element: HTMLElement;
  /** Shows a value, one of `choices` except for free text. Does not report it as a pick. */
  show(value: string, choices: readonly string[]): void;
  enable(on: boolean): void;
  focus(): void;
}

export interface ControlOptions {
  key: string;
  choices: readonly string[];
  /** Ids of the elements that name and describe the control. */
  labelledBy: string;
  describedBy: string;
  /** A list where a pick does more than set its value: the arrows and letters open it while it is closed. */
  deliberate?: boolean;
  pick(value: string): void;
}
