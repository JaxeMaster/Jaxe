import type { Rules } from "../../state/rules.ts";
import "./facts.ts";

export const rules: Rules = {
  // Update-ShaderOptimizerView. `values.ts` knows the engine when it was picked; with Auto only the backend does.
  availability: (row, { facts }) => (row.key === "ShaderOptimizer" && facts.shaders?.rx6000 ? { enabled: false, why: "probe.newest" } : undefined),
};
