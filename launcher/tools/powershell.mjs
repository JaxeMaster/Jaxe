// Finds a PowerShell for the tools that read or run the PowerShell launcher's own code: JAXE_PWSH if it is set, else
// pwsh (PowerShell 7), else Windows PowerShell 5.1.
import { spawnSync } from "node:child_process";

const env = { ...process.env, POWERSHELL_TELEMETRY_OPTOUT: "1", POWERSHELL_UPDATECHECK: "Off" };
let found;

export function powershell() {
  if (found) return found;
  const names = process.env.JAXE_PWSH ? [process.env.JAXE_PWSH] : ["pwsh", "powershell.exe"];
  found = names.find((name) => spawnSync(name, ["-NoProfile", "-Command", "exit 0"], { env }).status === 0);
  if (!found) {
    throw new Error("This needs PowerShell to read release/jaxe.ps1. Install PowerShell 7 or set JAXE_PWSH to its path.");
  }
  return found;
}

/** Runs a script file. Throws with its error output when it fails. */
export function runScript(file, args) {
  const run = spawnSync(powershell(), ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", file, ...args], {
    env,
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });
  if (run.error) throw run.error;
  if (run.status !== 0) throw new Error(`${file} failed:\n${run.stderr || run.stdout}`);
  return run.stdout;
}
