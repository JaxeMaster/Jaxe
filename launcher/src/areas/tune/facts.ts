import type { Text } from "../../state/i18n.ts";

/** What the last Tune of this session ended with. */
export interface TuneResult {
  head: Text;
  /** One line for each run of the game. */
  results: Text[];
  /** What Undo puts back: what the last Tune that changed something changed. */
  changes: { key: string; from: string; to: string }[];
}

declare module "../../state/facts.ts" {
  interface Facts {
    /** Null once it was undone. */
    tune: TuneResult | null;
    /**
     * The benchmark that was scored last in this session. `id` names its folder. `notes` is what its report does not
     * say: what was decided about CPU balancing, and a file that could not be written.
     */
    benchmark: { id: string; notes: Text[] };
  }
}
