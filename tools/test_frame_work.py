"""Local fixtures for the frame and cache tools."""
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import shader_corpus

from drive_soak import measure
from gpu_replay import recurring_sequences
from shader_corpus import coverage, inventory
from warm_reset import transfer


class FrameTools(unittest.TestCase):
    def test_reset_handles_recent_pipeline_hints_alongside_warm_order(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            hints = ["recent-order-v1.txt", "warm-order-v1.txt"]
            for name in hints:
                (root / name).write_bytes(b"hint")
            self.assertEqual(transfer(root), (hints, None))
            names, backup = transfer(root, apply=True)
            self.assertEqual(names, hints)
            for name in hints:
                self.assertFalse((root / name).exists())
            transfer(root, restore=backup, apply=True)
            for name in hints:
                self.assertEqual((root / name).read_bytes(), b"hint")

    def test_reset_preview_isolation_restore_and_collision(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            for name in ("warm-order-v1.txt", "created-shaders.bin", "unrelated"):
                (root / name).write_bytes(b"keep")
            self.assertEqual(transfer(root), (["warm-order-v1.txt"], None))
            _, backup = transfer(root, apply=True)
            self.assertFalse((root / "warm-order-v1.txt").exists())
            for name in ("created-shaders.bin", "unrelated"):
                self.assertEqual((root / name).read_bytes(), b"keep")
            new = root / "warm-order-v1.txt"
            new.write_bytes(b"new")
            with self.assertRaises(FileExistsError):
                transfer(root, restore=backup, apply=True)
            self.assertEqual(new.read_bytes(), b"new")
            new.unlink()
            transfer(root, restore=backup, apply=True)
            self.assertEqual(new.read_bytes(), b"keep")

    def test_sequences_require_adjacent_indexed_draws_and_matching_state(self):
        def frame():
            return dict(records=[dict(draw=i, instances=1, indices=3, indexed=True,
                                      signature=dict(index=["ib", 0], programs=["ab"]))
                                 for i in range(4, 7)])
        a, b = frame(), frame()
        self.assertEqual(recurring_sequences([a, b])[0]["first_draws"], [[4], [4]])
        for key, value in (("draw", 12), ("indexed", False), ("instances", 8)):
            b = frame()
            b["records"][1][key] = value
            self.assertEqual(recurring_sequences([a, b]), [])
        b = frame()
        b["records"][1]["signature"]["index"] = ["ib", 4]
        self.assertEqual(recurring_sequences([a, b]), [])

    def test_missing_in_both_builds_and_input_failures_are_reported(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / "ok.dxil").touch()
            audit = inventory(root, root, {"ok.dxil", "lost.dxil"})
            self.assertEqual(audit["missing_both"], ["lost.dxil"])
            report = root / "out.log"
            report.write_text("JAXE_COVERAGE 01 1 0 0 1\nJAXE_COVERAGE 02 0 0 1 0\n"
                              "JAXE_COVERAGE 03 1 1 0 0\n", encoding="utf-8")
            self.assertEqual([r["state"] for r in coverage(report)],
                             ["missing", "duplicate", "complete"])

    def test_shader_checker_requires_matching_input_records_even_with_identical_dxil(self):
        complete = "JAXE_COVERAGE first 1 1 0 0\n"
        duplicate = "JAXE_COVERAGE second 0 0 1 0\n"
        good = complete + duplicate
        cases = [
            (good, duplicate + complete, 0),
            (good, complete, 1),
            (complete, good, 1),
            (good, good.replace("second", "third"), 1),
            (good, complete + duplicate * 2, 1),
            (good.replace("1 1", "1 0"), good, 1),
            (good, "", 2),
            ("", good, 2),
            (complete, complete, 1),
            (good, good.replace(" 0 0 1 0", " 1 1 0 0"), 1),
            (good, good + "containers   2 (1 duplicates skipped)\n", 1),
        ]
        with tempfile.TemporaryDirectory() as work:
            for i, (a, b, expected) in enumerate(cases):
                def translate(args, *, env, stdout, **kwargs):
                    (Path(env["JAXE_EMIT_DUMP"]) / "identical.dxil").write_bytes(b"same")
                    rows = a if Path(stdout.name).stem == "a" else b
                    stdout.write((rows + "containers   2 (1 duplicates skipped)\n").encode())
                out = Path(work) / str(i)
                args = ["shader_corpus.py", sys.executable, sys.executable, work,
                        "--expected", "1", "--output", str(out)]
                with self.subTest(case=i), patch.object(sys, "argv", args), \
                        patch.object(shader_corpus.subprocess, "run", translate), \
                        patch("sys.stdout", new=io.StringIO()):
                    self.assertEqual(shader_corpus.main(), expected)
                    self.assertTrue((out / "coverage.json").exists())

    def test_endurance_detects_growth_and_rejects_lost_laps(self):
        log = "\n".join(f"lap {i} start unix={10*i}\nlap {i} end unix={10*i+9}" for i in range(1, 4))
        rows = [dict(unix_ms=(10*i+j)*1000, ram_private_mb=2000+100*i, vram_used_mb=8000)
                for i in range(1, 4) for j in (7, 8, 9)]
        report = measure(log, rows)["growth"]
        self.assertTrue(report["ram_private_mb"]["investigate"])
        self.assertFalse(report["vram_used_mb"]["investigate"])
        self.assertNotIn("working_set_mb", report)
        measured = [dict(x, working_set_mb=6000-x["unix_ms"]//1000) for x in rows]
        result = measure(log, measured)["growth"]
        self.assertEqual(result["working_set_mb"]["mib_per_hour"], -3600)
        self.assertEqual(result["vram_used_mb"]["mib_per_hour"], 0)
        self.assertEqual(result["ram_private_mb"]["observed_seconds"], 20)
        for broken in (rows[:1] + rows, [rows[1], rows[0], *rows[2:]]):
            with self.assertRaisesRegex(ValueError, "timestamp"):
                measure(log, broken)
        for bad in (log.replace("lap 2 end", "lost"), log + "DEATH/RESPAWN"):
            with self.assertRaises(ValueError):
                measure(bad, rows)


if __name__ == "__main__":
    unittest.main()
