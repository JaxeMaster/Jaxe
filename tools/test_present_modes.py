"""Offline diagnostic fixtures, without a game or an ETW session."""
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import present_modes as modes


class PresentModes(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.csv = Path(temp.name) / "trace.csv"

    def test_separate_chains_and_ignore_other_processes(self):
        self.csv.write_text("ProcessID,SwapChainAddress,PresentMode\n"
                            "12,A,Hardware: Independent Flip\n12,A,Composed: Flip\n"
                            "12,B,Unknown\n13,A,Composed: Flip\n", encoding="utf-8-sig")
        self.assertEqual(modes.summarize(self.csv, 12)["presents_by_chain_and_mode"],
                         {"A": {"Hardware: Independent Flip": 1, "Composed: Flip": 1},
                          "B": {"Unknown": 1}})
        with self.assertRaises(ValueError):
            modes.summarize(self.csv, 14)

    def test_capture_is_timed_and_does_not_replace_a_trace(self):
        with patch.object(modes.subprocess, "run") as run:
            modes.capture(Path(sys.executable), self.csv, 12, 20)
            command = run.call_args.args[0]
            self.assertEqual(command[1:3], ["--process_id", "12"])
            self.assertEqual(command[command.index("--timed")+1], "20")
            self.assertNotIn("--stop_existing_session", command)
            self.csv.touch()
            with self.assertRaises(FileExistsError):
                modes.capture(Path(sys.executable), self.csv, 12, 20)
            run.assert_called_once()

    def test_missing_display_telemetry_is_rejected(self):
        for text in ("ProcessID\n12\n", "ProcessID,SwapChainAddress,PresentMode\n12,A,\n"):
            self.csv.write_text(text)
            with self.assertRaises(ValueError):
                modes.summarize(self.csv, 12)


if __name__ == "__main__":
    unittest.main()
