"""Suggest scoped Jaxe checks, without running any tests or changing files."""

import argparse
import re
import subprocess


def git(*args):
    return subprocess.check_output(["git", *args]).decode("utf-8", errors="surrogateescape")


def changed(base):
    rev = git("merge-base", "--", base, "HEAD").strip() if base else "HEAD"
    # Keep both sides even when a local edit masks a staged or committed edit.
    diff = ["diff", "--no-renames", "--name-only", "-z"]
    tracked = git(*diff, "--") + git(*diff, "--cached", "HEAD", "--")
    if base:
        tracked += git(*diff, rev, "HEAD", "--")
    new = git("ls-files", "--others", "--exclude-standard", "-z")
    return sorted(set((tracked + new).split("\0")) - {""})


def plan(paths):
    commands, checks = set(), set()
    for path in paths:
        path = path.replace("\\", "/").removeprefix("./")
        crate = re.match(r"crates/(jaxe-[a-z0-9-]+)/", path)
        if crate:
            commands.add(f"cargo test --locked -p {crate[1]} --lib")
            checks.add("Follow callers across crates. Test affected features and assess hot-path impact.")
        if path.startswith("apps/jaxe/"):
            commands.add("cargo test --locked -p jaxe")
            checks.add("Exercise the actual CLI, launcher handoff and fallback.")
        if path.startswith(("crates/jaxe-gpu/", "crates/jaxe-shader/", "crates/jaxe-pipeline/", "shaders/")):
            checks.add(
                "Check GPU lifetime, cache keys, device validation and matched visuals. Apply jaxe-performance."
            )
        if path.startswith(("shaders/", "crates/jaxe-shader/")):
            commands.update(
                ["cargo test --locked -p jaxe-shader --lib", "cargo test --locked -p jaxe-gpu --lib"]
            )
            checks.add("Check cold translation and warm reuse, replacement and fallback.")
        if path.startswith(("release/", "locales/", "tools/launcher-exe/")):
            checks.add(
                "Choose the matching tools/test*.ps1 suite from jaxe-regression. Verify effective settings, persistence and packaging."
            )
        elif path == "bindings.ini":
            checks.add("Check input, displayed prompt, rebinding, conflict and restart.")
        elif path.startswith("tools/"):
            checks.add("Exercise the tool with both working and failing fixtures.")
            if re.fullmatch(r"tools/test[-_][a-z0-9_]+\.ps1", path):
                checks.add(f"Check parameters and prerequisites of {path} before running with -STA.")
        elif path in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml") or path.startswith(".cargo/"):
            commands.add("cargo check --locked --workspace")
            checks.add("Inspect dependency and feature changes. Test affected packages.")
        elif path.startswith(".agents/") or path in (
            "AGENTS.md",
            "CLAUDE.md",
            ".github/copilot-instructions.md",
        ):
            commands.add("python -B -m unittest discover -s .agents/tests")
            checks.add("Check routing, skill validation and a realistic request.")
        elif path.endswith(".md"):
            checks.add("Check documented commands, links and defaults against source.")
        elif not (crate or path.startswith(("apps/jaxe/", "shaders/"))):
            checks.add(f"Unmapped path {path!r}. Trace its consumers and choose a direct check.")
    return sorted(commands), sorted(checks)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="Include committed changes since the merge base with this ref")
    parser.add_argument("paths", nargs="*", help="Explicit repo-relative paths instead of local changes")
    args = parser.parse_args()
    if args.paths and args.base:
        parser.error("Choose explicit paths or --base.")
    if not args.paths and git("rev-parse", "--show-prefix").strip():
        parser.error("Run from the repository root.")
    paths = args.paths or changed(args.base)
    if not paths:
        parser.error("No changed paths found. Supply paths or --base for committed work.")
    commands, checks = plan(paths)
    print(f"Plan only for {len(paths)} files. No tests run.")
    for item in commands + checks:
        print("-", item)


if __name__ == "__main__":
    main()
