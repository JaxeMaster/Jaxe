import json
from pathlib import Path
import sys
import tempfile
import unittest

from gpu_replay import difference
from shader_corpus import compare
from regression_batch import run


class Regression(unittest.TestCase):
    def test_resumes_failed_step_and_keeps_attempts(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root)
            missing = directory / "missing"
            plan = {"pass": [sys.executable, "-c", "print(1)"],
                    "retry": [sys.executable, "-c", "open({!r})".format(str(missing))]}
            self.assertEqual(run(directory, plan, "build", False), 1)
            missing.touch()
            with self.assertRaises(ValueError):
                run(directory, plan, "changed", True)
            self.assertEqual(run(directory, plan, "build", True), 0)
            steps = json.loads((directory / "results.json").read_text())["steps"]
            self.assertEqual(len(steps["pass"]), 1)
            self.assertEqual([a["status"] for a in steps["retry"]], ["failed", "passed"])
            self.assertIn("retry-2.log", (directory / "report.md").read_text())

    def test_timeout_keeps_completed_steps_and_retries_with_a_longer_deadline(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root)
            plan = {"first": [sys.executable, "-c", "pass"],
                    "slow": [sys.executable, "-c", "import time; time.sleep(1.5)"]}
            with self.assertRaises(ValueError):
                run(directory, plan, "build", False, 0)
            self.assertEqual(run(directory, plan, "build", False, 1), 1)
            self.assertIn("timeout", (directory / "report.md").read_text())
            self.assertEqual(run(directory, plan, "build", True, 10), 0)
            steps = json.loads((directory / "results.json").read_text())["steps"]
            self.assertEqual(len(steps["first"]), 1)
            self.assertEqual([a["status"] for a in steps["slow"]], ["timeout", "passed"])

    def test_shader_report_rejects_empty_changed_and_missing_outputs(self):
        with tempfile.TemporaryDirectory() as root:
            a, b = Path(root) / "a", Path(root) / "b"
            a.mkdir()
            b.mkdir()
            with self.assertRaises(ValueError):
                compare(a, b)
            (a / "first.dxil").write_bytes(b"program")
            (a / "second.dxil").write_bytes(b"other")
            (b / "first.dxil").write_bytes(b"changed")
            with self.assertRaises(ValueError):
                compare(a, b, 3)
            report = compare(a, b, 2)
            self.assertEqual(report["changed"], ["first.dxil"])
            self.assertEqual(report["missing"], ["second.dxil"])
            for p in a.iterdir():
                (b / p.name).write_bytes(p.read_bytes())
            self.assertEqual(compare(a, b)["identical"], 2)

    def test_draws_ignore_event_renumbering_but_find_output_difference(self):
        draw = dict(draw=1, indices=3, instances=1, event=2, targets=[123])
        a = dict(records=[draw])
        b = dict(records=[dict(draw, event=4)])
        self.assertIsNone(difference(a, b))
        b["records"][0]["targets"] = [124]
        self.assertEqual(difference(a, b)["reason"], "targets")
        self.assertEqual(difference(a, dict(records=[]))["reason"], "missing draw")


if __name__ == "__main__":
    unittest.main()
