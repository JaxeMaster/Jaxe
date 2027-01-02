import type { Question } from "../../bridge/types.ts";
import { showQuestion } from "../../shell/jobs.ts";

/** Whether an action did what it should. The page's quick actions answer with nothing, or with a message to show. */
export async function done(answer: Promise<Question | null | undefined>): Promise<boolean> {
  const said = await answer;
  if (said) void showQuestion(said);
  // Undefined: refused, and the player was told.
  return said === null;
}
