"""Synthetic Jaxe captures. No game, installation, network or GPU required."""

import csv
import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "skills/jaxe-performance/scripts/compare.py"
SPEC = importlib.util.spec_from_file_location("jaxe_compare", SCRIPT)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


def fixture(root, mode="flat", *, cli=False, switch=False, runs=8):
    for i, name in enumerate(("A1", "B1", "B2", "A2", "A3", "B3", "B4", "A4")[:runs]):
        b = name.startswith("B")
        folder = root / name
        folder.mkdir()
        start = 1800000000 + 300 * i
        (folder / "done.txt").write_text("drive benchmark done")
        (folder / "tp-log.txt").write_text(
            "route: 6 points, 4698.6 m a lap, 1 laps, speed=50, up 6 m\n"
            f"lap 1 start unix={start}.000 utc=test\n"
            f"lap 1 end unix={start + 94}.000 utc=test (finished)\n"
            f"fly: finished: 1 lap(s), 4698.6 m in 4700 frames unix={start + 94}.000 frame 5000\n"
            "fly deaths/respawns seen 0 (must be 0; clean)\n"
        )
        sha = ("b" if b and not switch else "a") * 64
        settings = (
            f"JAXE_DRIVE_BENCH=1\nJAXE_DRIVE_LAPS=1\nJAXE_PERF_LOG=1\n"
            f"JAXE_DRIVE_DIR={name}\nJAXE_DRIVE_DONE={name}\\done.txt\n"
            "JAXE_DRIVE_SPEED=50\nJAXE_FRAME_RATE=60\n"
        )
        if switch:
            settings += f"JAXE_COPY_SLAB_REUSE={int(b)}\n"
        if cli:
            (folder / "profile.txt").write_text(f"{sha}\nrun fixture\n" + settings)
            folder = folder / "logs"
            folder.mkdir()
        else:
            (folder / "settings-1.txt").write_text(
                f"CPU | GPU\n1080p, BENCHMARK RUN\nengine=jaxe.exe sha256={sha} rxStamp= flareControl=True\n"
                "shaderDirectory=bin\ncommand: run fixture\ngame: detail = High\n" + settings,
                encoding="utf-16",
            )
        with (folder / "perf-1.csv").open("w", newline="") as out:
            writer = csv.writer(out)
            writer.writerow(
                [
                    "unix_ms",
                    "present_us",
                    "present_max_ms",
                    "shader_cache_misses",
                    "pipelines_making",
                    "vram_used_mb",
                    "vram_budget_mb",
                    "dropped",
                ]
            )
            for j in range(96):
                times = [20000] * 50
                if b and mode == "tail":
                    times = [20000] * 48 + [23800, 16200]
                if name == "B2" and mode == "freeze" and j == 67:
                    times = [20000] * 25 + [500000]
                writer.writerow(
                    [
                        (start + j) * 1000,
                        " ".join(map(str, times)),
                        max(times) / 1000,
                        4,
                        0,
                        7000 - 428 * b,
                        7800,
                        0,
                    ]
                )


class DriveTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def cli(self, expected, *args):
        p = subprocess.run(
            [sys.executable, "-B", str(SCRIPT), str(self.root), *args],
            check=False,
            capture_output=True,
            text=True,
        )
        self.assertEqual(p.returncode, expected, p.stdout[:300] + p.stderr)
        return json.loads(p.stdout)

    def test_control_and_intervals(self):
        fixture(self.root)
        report = self.cli(0)
        self.assertEqual(report["status"], "TIMING_CLEAR")
        run = report["runs"]["A1"]["metrics"]
        self.assertEqual((run["frames"], run["fps"], run["seconds"], run["p999_ms"]), (4450, 50, 89, 20))

    def test_launcher_redactions_need_review_and_preserve_regressions(self):
        fixture(self.root)
        for folder in self.root.iterdir():
            path = folder / "settings-1.txt"
            data = path.read_text(encoding="utf-16")
            data = data.replace(f"JAXE_DRIVE_DIR={folder.name}", "JAXE_DRIVE_DIR=<redacted>")
            data = data.replace(f"JAXE_DRIVE_DONE={folder.name}\\done.txt", "JAXE_DRIVE_DONE=<redacted>")
            path.write_text(data + "JAXE_CACHE_DIR=<redacted>\n", encoding="utf-16")
        self.assertEqual(self.cli(3)["status"], "REVIEW")
        path = self.root / "B1/perf-1.csv"
        data = path.read_text().splitlines()
        row = data[60].split(",")
        row[1] = "20000 " * 25 + "500000"
        row[2] = "500"
        data[60] = ",".join(row)
        path.write_text("\n".join(data))
        self.assertIn("h500", self.cli(1)["failures"])
        path = self.root / "A1/settings-1.txt"
        data = path.read_text(encoding="utf-16").replace(
            "JAXE_DRIVE_DONE=<redacted>", "JAXE_DRIVE_DONE=other"
        )
        path.write_text(data, encoding="utf-16")
        self.cli(2)

    def test_switch_on_one_binary(self):
        fixture(self.root, cli=True, switch=True)
        self.cli(2)
        self.cli(0, "--variable", "JAXE_COPY_SLAB_REUSE")

    def test_savings_do_not_offset_tails(self):
        fixture(self.root, mode="tail")
        report = self.cli(1)
        self.assertIn("p99_ms", report["failures"])
        self.assertAlmostEqual(report["summary"]["p99_ms"]["loss_pct"], 19)
        self.assertEqual(report["summary"]["vram_peak_mib"]["B"]["median"], 6572)
        self.assertEqual(report["summary"]["vram_peak_mib"]["block_deltas"], [-428, -428])

    def test_single_half_second_freeze_survives_medians(self):
        fixture(self.root, mode="freeze")
        report = self.cli(1)
        self.assertEqual(report["failures"], ["h500"])
        self.assertEqual(report["summary"]["h500"]["total_B"], 1)

    def test_one_block_is_only_a_screen(self):
        fixture(self.root, runs=4)
        self.cli(3)

    def test_diagnostics_visible_but_excluded_from_comparison(self):
        fixture(self.root, cli=True)
        path = self.root / "B1" / "profile.txt"
        path.write_text(path.read_text() + "JAXE_VRAM_TRACE=1\n")
        self.cli(2)
        self.root = self.root / "B1"
        self.assertIn("JAXE_VRAM_TRACE", self.cli(3, "--inspect")["blockers"])

    def test_exact_budget_and_noisy_measurements(self):
        a = gate.metrics([20000] * 5000)
        a.update(
            over_budget_rows=0, dropped_peak=0, boundary_max_ms=20, vram_peak_mib=1024, vram_median_mib=900
        )
        b = {**a, "p99_ms": 22.4, "fps": 48.5}
        runs = {k: {"metrics": a if k.startswith("A") else b} for k in gate.ORDER}
        self.assertEqual(gate.assess(runs)["status"], "TIMING_CLEAR")
        runs["B1"] = {"metrics": {**b, "fps": 45}}
        self.assertEqual(gate.assess(runs)["status"], "REVIEW")

    def test_hitch_rates_are_time_weighted(self):
        a = gate.metrics([20000] * 6000)
        a.update(
            over_budget_rows=0, dropped_peak=0, boundary_max_ms=20, vram_peak_mib=1024, vram_median_mib=900
        )
        runs = {k: {"metrics": a.copy()} for k in gate.ORDER}
        runs["B1"]["metrics"].update(h100=4)
        self.assertEqual(gate.assess(runs)["status"], "REVIEW")
        runs["B1"]["metrics"].update(h100=5)
        self.assertIn("h100", gate.assess(runs)["failures"])

    def test_memory_growth_requires_review_even_under_budget(self):
        fixture(self.root)
        for folder in self.root.glob("B*"):
            path = folder / "perf-1.csv"
            path.write_text(path.read_text().replace(",6572,", ",7500,"))
        report = self.cli(3)
        self.assertEqual(report["summary"]["over_budget_rows"]["B"]["max"], 0)
        self.assertEqual(report["summary"]["vram_peak_mib"]["block_deltas"], [500, 500])

    def test_missing_or_mismatched_evidence(self):
        fixture(self.root)
        for file, old, bad in [
            ("tp-log.txt", "(finished)", "(stopped)"),
            ("tp-log.txt", "seen 0", "seen 1"),
            ("tp-log.txt", "speed=50", "speed=80"),
            ("done.txt", "drive benchmark done", "STOP"),
            ("settings-1.txt", "1080p", "720p"),
            ("settings-1.txt", "JAXE_FRAME_RATE=60", "JAXE_GPU_TIMING=0"),
            ("settings-1.txt", "JAXE_FRAME_RATE=60", "JAXE_FRAME_RATE=60\nJAXE_FRAME_RATE=60"),
            ("perf-1.csv", "present_us", "present_p99_ms"),
            ("perf-1.csv", "20000 20000", "0 20000"),
            ("perf-1.csv", "20000 20000", "1000 1000"),
            ("perf-1.csv", "20.0,4,0", "20.0,4,1"),
            ("perf-1.csv", "20.0,4,0", "nan,4,0"),
            ("perf-1.csv", ",7800,0", ",0,0"),
        ]:
            with self.subTest(file=file, bad=bad):
                path = self.root / "B1" / file
                encoding = "utf-16" if file.startswith("settings") else "utf-8"
                orig = path.read_text(encoding=encoding)
                self.assertIn(old, orig)
                path.write_text(orig.replace(old, bad), encoding=encoding)
                with self.assertRaises(ValueError):
                    gate.compare(self.root, "engine")
                path.write_text(orig, encoding=encoding)

    def test_coverage_and_time_order(self):
        fixture(self.root)
        path = self.root / "B1" / "perf-1.csv"
        lines = path.read_text().splitlines(keepends=True)
        for rows in (lines[:-4], lines[:30] + lines[31:], lines[:20] + lines[19:]):
            path.write_text("".join(rows))
            with self.assertRaises(ValueError):
                gate.compare(self.root, "engine")
        path.write_text("".join(lines))
        (self.root / "B1").rename(self.root / "tmp")
        (self.root / "B2").rename(self.root / "B1")
        (self.root / "tmp").rename(self.root / "B2")
        self.cli(2)

    def test_hitch_boundaries_and_nearest_rank(self):
        run = gate.metrics([20000] * 3996 + [49999, 50000, 100000, 500000])
        self.assertEqual((run["h50"], run["h100"], run["h500"], run["p999_ms"]), (3, 2, 1, 20))
        self.assertAlmostEqual(run["h50_per_min"], 180 / run["seconds"])


if __name__ == "__main__":
    unittest.main()
