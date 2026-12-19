"""Offline checks for Jaxe PR drafts and selection of regression suites."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SKILLS = Path(__file__).resolve().parents[1] / "skills"
PLAN = SKILLS / "jaxe-regression/scripts/plan.py"
CHECK = SKILLS / "jaxe-pr/scripts/check.py"
DRAFT = """## Problem
Switching profiles loses the frame cap.
## Change
Restore the saved choice after a profile change.
## Verification
A saved cap of 30 reset to 60 before the fix and now stays at 30.
## Risks and rollback
Revert the settings change if a fresh profile no longer uses its defaults.
"""


class WorkflowTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)

    def invoke(self, script, *args, expected=0):
        proc = subprocess.run(
            [sys.executable, "-B", str(script), *args],
            cwd=self.work,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, expected, proc.stdout + proc.stderr)
        return proc.stdout

    def draft(
        self,
        body=DRAFT,
        branch="fix/restore-frame-cap",
        title="Restore the saved frame cap",
        expected=0,
        extra=(),
    ):
        (self.work / "draft.md").write_text(body, encoding="utf-8")
        return self.invoke(
            CHECK, "--branch", branch, "--title", title, "--body", "draft.md", *extra, expected=expected
        )

    def test_titles_branches_and_sections(self):
        self.draft()
        self.draft(branch="Fix/works_now", expected=1)
        self.draft(title="WIP changes", expected=1)
        self.draft(
            body=DRAFT.replace("## Problem", "## Change").replace(
                "## Change\nRestore", "## Problem\nRestore"
            ),
            expected=1,
        )
        self.draft(body=DRAFT.replace("## Verification", "## Test plan"), expected=1)
        self.draft(
            body=DRAFT.replace("Switching profiles loses the frame cap.", "<!-- details -->"), expected=1
        )

    def test_performance_required_by_kind_or_flag(self):
        self.draft(branch="perf/save-memory", expected=1)
        self.draft(extra=("--performance",), expected=1)
        draft = DRAFT.replace("## Risks", "## Performance\nGPU unavailable. Timing unverified.\n## Risks")
        self.draft(draft, branch="perf/save-memory")

    def test_leaks_are_flagged_without_echo(self):
        for private in [r"C:\Users\tester\private.log", "https://example.org/report?sig=private"]:
            output = self.draft(body=DRAFT + f"\n<!-- {private} -->", expected=1)
            self.assertNotIn(private, output)

    def test_scoped_plan_deduplicates_crates(self):
        output = self.invoke(
            PLAN,
            r"crates\jaxe-gpu\src\draw.rs",
            "crates/jaxe-gpu/src/heaps.rs",
            "shaders/a.hlsl",
            "release/jaxe.ps1",
            "unknown.cfg",
        )
        self.assertEqual(output.count("cargo test --locked -p jaxe-gpu --lib"), 1)
        self.assertIn("cargo test --locked -p jaxe-shader --lib", output)
        self.assertIn("unknown.cfg", output)
        self.assertEqual(list(self.work.iterdir()), [])

    def test_git_selection_in_disposable_repository(self):
        def git(*args):
            return subprocess.check_output(
                [
                    "git",
                    "-c",
                    "core.hooksPath=disabled",
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgSign=false",
                    *args,
                ],
                cwd=self.work,
            )

        git("init", "--quiet")
        (self.work / "root.txt").write_text("base")
        git("add", "root.txt")
        git("commit", "-qm", "Base fixture")
        self.invoke(PLAN, expected=2)
        (self.work / "branch.txt").write_text("committed")
        git("add", "branch.txt")
        git("commit", "-qm", "Branch fixture")
        (self.work / "root.txt").write_text("staged")
        git("add", "root.txt")
        (self.work / "root.txt").write_text("base")
        (self.work / "branch.txt").write_text("unstaged")
        (self.work / "new.txt").write_text("untracked")
        before = git("status", "--porcelain")
        output = self.invoke(PLAN, "--base", "HEAD~1")
        for path in ("new.txt", "root.txt", "branch.txt"):
            self.assertIn(path, output)
        self.assertEqual(git("status", "--porcelain"), before)


if __name__ == "__main__":
    unittest.main()
