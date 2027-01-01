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
        (folder / "stderr.log").write_text("optimization work " + " ".join(f"{k}=1" for k in gate.COUNTERS))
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
                if b and mode == "fps":
                    times = [20833] * 47 + [20849]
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


class WindowFocusTests(unittest.TestCase):
    def test_scoring_rejects_lost_or_unknown_focus_only_inside_the_lap(self):
        with tempfile.TemporaryDirectory() as root:
            fixture(Path(root), runs=1)
            path = Path(root) / "A1" / "perf-1.csv"
            lines = path.read_text().splitlines()
            start = 1800000000000

            def score(value):
                flags = ["window_foreground"] + ["1"] * (len(lines) - 1)
                flags[11] = value
                flags[-1] = "0"  # After the lap.
                text = "\n".join(f"{line},{flag}" for line, flag in zip(lines, flags))
                return gate.score(text, start, start + 94000)

            self.assertGreater(score("1")["fps"], 0)
            for value in ("0", "", "unknown"):
                with self.assertRaisesRegex(ValueError, "window focus"):
                    score(value)


class ActivationTests(unittest.TestCase):
    def test_partial_interval_and_exclusions_do_not_inflate_unexpected_skips(self):
        def row(second, data):
            return f"2026-01-01T00:00:{second:02d}.000Z  INFO jaxe_gpu::work: {data}"
        skip = "pipeline skips in interval excluded=17 other=2 overflow_keys=0"
        text = "\n".join([
            row(0, "runtime activity groups=14"),
            row(5, skip), row(5, "runtime activity groups=23"),
            row(10, skip),
            row(10, 'top skipped pipeline count=17 reason="refused" pipeline=abc exclusion="lamp"'),
            row(10, "runtime activity groups=27"),
            row(15, "runtime activity groups=27"), row(20, skip),
        ])
        result = gate.lap_activity(text, 1767225601000, 1767225616000)
        self.assertEqual(result["skips"]["excluded"], 17)
        self.assertEqual(result["skips"]["other"], 2)
        self.assertEqual(result["skips"]["boundary_other"], 2)
        self.assertEqual(result["skips"]["top_exclusions"], {"lamp": 17})
        self.assertEqual(result["deltas"]["groups"], 4)
        self.assertNotIn("lighting", result["deltas"])
        self.assertIsNone(gate.lap_activity("", 0, 1000)["skips"])
        with self.assertRaisesRegex(ValueError, "reset"):
            gate.lap_activity(text.replace("groups=27", "groups=22"), 1767225601000, 1767225616000)

    def test_frame_work_requires_streamed_hits_and_distinguishes_barrier_producers(self):
        base = "optimization work " + " ".join(f"{k}=1" for k in gate.COUNTERS)
        base += "\nruntime activity " + " ".join(f"{k}=4" for k in gate.RUNTIME_COUNTERS)
        scope = "shader barrier producer scope draw=1 compute=2 mixed=0 unknown=0 indirect=0 other=0"
        work = ("frame work activity static_blas=1 async_release=2 sync_fallback=0 mip_hits=0 "
                "mip_misses=4 idle_evictions=1 rebar=0 pressure_credit=0 urgent=1 scratch=1 "
                "empty=0 feedback=0 wire=0 rt_paused=0")
        with tempfile.TemporaryDirectory() as d:
            log = Path(d) / "stderr.log"
            def require(key):
                return subprocess.run([sys.executable, "-B", str(SCRIPT), d, "--activity",
                                       "--require", key], capture_output=True, text=True)
            log.write_text(base)
            self.assertIn("not measured", require("mip_hits").stdout)
            log.write_text("\n".join((base, scope, work)))
            self.assertEqual(require("bc7_hits").returncode, 0)
            self.assertIn("inactive", require("mip_hits").stdout)
            self.assertEqual(require("async_release").returncode, 0)
            self.assertEqual(require("barrier_compute").returncode, 0)
            log.write_text(base + "\n" + work.replace("mip_hits=0", "mip_hits=3"))
            self.assertEqual(require("mip_hits").returncode, 0)
        for broken in (work + "\n" + work.replace("async_release=2", "async_release=1"),
                       work.replace(" mip_hits=0", ""), scope.replace(" draw=1", "")):
            with self.assertRaises(ValueError):
                gate.activation(base + "\n" + broken)

    def test_cache_activity_reports_rejections_without_counting_them_as_success(self):
        old = "optimization work " + " ".join(f"{k}=1" for k in gate.COUNTERS)
        old += "\nruntime activity " + " ".join(f"{k}=0" for k in gate.RUNTIME_COUNTERS)
        self.assertNotIn("packed_hits", gate.activation(old)["totals"])
        extra = " ".join(f"{k}=0" for k in gate.CACHE_COUNTERS + gate.REJECTIONS)
        sample = old + " " + extra.replace("bc1_size=0", "bc1_size=23")
        activity = gate.activation(sample)
        self.assertIn("bc1_size=23", activity["reasons"]["gpu_decode"])
        self.assertNotIn("bc1_size", activity["inactive"])
        self.assertIn("packed_hits", activity["inactive"])
        with self.assertRaises(ValueError):
            gate.activation(old + " packed_hits=1")
        with self.assertRaises(ValueError):
            gate.activation(sample + "\n" + old + " " + extra)

    def test_runtime_detail_distinguishes_checks_from_hits_and_preserves_older_logs(self):
        base = "optimization work " + " ".join(f"{k}=1" for k in gate.COUNTERS)
        keys = gate.RUNTIME_COUNTERS + gate.CACHE_COUNTERS + gate.REJECTIONS
        old = "runtime activity " + " ".join(f"{k}=0" for k in keys)
        fields = dict.fromkeys(gate.DETAIL_FIELDS, 0)
        fields.update(static_checks=2, static_dirty=2, ahead_single=4, bc1_depth=7)
        sample = old + " " + " ".join(f"{k}={v}" for k, v in fields.items())
        work = gate.activation(base + "\n" + sample)
        self.assertNotIn("static_reuse", gate.activation(base + "\n" + old)["totals"])
        self.assertEqual(work["totals"]["static_reuse"], 0)
        self.assertNotIn("static_dirty", work["inactive"])
        self.assertEqual(work["reasons"]["static_reuse"], "static_dirty=2")
        self.assertEqual(work["reasons"]["ahead_upload_bytes"], "ahead_single=4")
        self.assertEqual(work["reasons"]["gpu_decode"], "bc1_depth=7")
        for later in (old, sample.replace("static_checks=2", "static_checks=1"),
                      sample.replace("static_dirty=2", "static_dirty=0")):
            with self.assertRaises(ValueError):
                gate.activation("\n".join([base, sample, later]))
        with self.assertRaises(ValueError):
            gate.activation("\n".join([base, old, sample]))

    def test_inactive_reason_expires_after_real_work(self):
        base = "optimization work " + " ".join(f"{k}=1" for k in gate.COUNTERS)
        def sample(n):
            return "runtime activity counts=" + " ".join(f"{k}={n}" for k in gate.RUNTIME_COUNTERS)
        first = base + "\n" + sample(0) + " inactive=bc7_hits (no retained repeat)"
        self.assertEqual(gate.activation(first)["reasons"]["bc7_hits"], "no retained repeat")
        self.assertFalse(gate.activation(first + "\n" + sample(1))["reasons"])
        self.assertNotIn("bc7_hits", gate.activation(base)["totals"])
        with self.assertRaises(ValueError):
            gate.activation(first + "\n" + sample(1) + "\n" + sample(0))

    def test_inactive_missing_and_reset_are_not_accepted_as_work(self):
        def sample(n):
            return "optimization work " + " ".join(f"{k}={n}" for k in gate.COUNTERS)
        self.assertIn("idle_ready", gate.activation(sample(0))["inactive"])
        self.assertFalse(gate.activation(sample(1))["inactive"])
        self.assertFalse(gate.activation("JAXE_IDLE_PREWARM=1")["totals"])
        with self.assertRaises(ValueError):
            gate.activation(sample(1) + "\n" + sample(0))
        with self.assertRaises(ValueError):
            gate.activation("optimization work idle_ready=1")


class LauncherSettingsTests(unittest.TestCase):
    def test_engine_line_after_launcher_cpu_policy_line_is_found_and_policy_kept(self):
        base = (
            "CPU | GPU\n1080p, BENCHMARK RUN\n{extra}engine=jaxe.exe sha256=" + "a" * 64
            + " rxStamp= flareControl=True\nshaderDirectory=bin\ncommand: run fixture\ngame: detail = High\n"
            "JAXE_DRIVE_BENCH=1\nJAXE_DRIVE_LAPS=1\nJAXE_PERF_LOG=1\n"
            "JAXE_DRIVE_DIR=X\nJAXE_DRIVE_DONE=X\\done.txt\n"
        )
        plain, _ = gate.settings(base.format(extra=""))
        policy, _ = gate.settings(base.format(extra="cpuPolicy=Ryzen off vendor=AuthenticAMD\n"))
        self.assertEqual(plain["engine"], "a" * 64)
        self.assertEqual(policy["engine"], "a" * 64)
        self.assertIn("cpuPolicy=Ryzen off vendor=AuthenticAMD", policy)
        with self.assertRaises(ValueError):
            gate.settings(base.format(extra="").replace("engine=", "motor="))


class MergeTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.drive = self.root / "drive"
        self.drive.mkdir()
        self.git("init", "--quiet")
        self.path = self.root / "crates/jaxe-gpu/src/draw.rs"
        self.path.parent.mkdir(parents=True)
        self.path.write_text("before")
        self.base = self.commit()
        self.path.write_text("after")
        self.head = self.commit()

    def git(self, *args):
        return subprocess.check_output(
            [
                "git", "-c", "core.hooksPath=disabled", "-c", "user.name=Fixture",
                "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false", *args,
            ],
            cwd=self.root,
            text=True,
        ).strip()

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "fix(gpu): handle a missing draw")
        return self.git("rev-parse", "HEAD")

    def check_merge(self, *args, expected=1):
        proc = subprocess.run(
            [
                sys.executable, "-B", str(SCRIPT.with_name("merge.py")),
                "--base", self.base, "--head", self.head, *args,
            ],
            cwd=self.root,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, expected, proc.stdout + proc.stderr)
        return proc.stdout

    def record(self, root, **changes):
        builds = {"base": self.base, "head": self.head, "A": "a" * 64, "B": "b" * 64}
        (root / "builds.json").write_text(json.dumps({**builds, **changes}))

    def test_engine_changes_need_explicit_evidence_but_docs_can_use_no_gameplay(self):
        self.assertIn("HOLD", self.check_merge())
        self.assertIn("HOLD", self.check_merge("--no-gameplay", "No speed claim"))
        self.base = self.head
        self.path.rename(self.root / "example.md")
        self.head = self.commit()
        self.assertIn("HOLD", self.check_merge())
        self.base = self.head
        (self.root / "example.md").write_text("documentation")
        self.head = self.commit()
        self.assertIn("No engine", self.check_merge("--no-gameplay", "Only documentation", expected=0))

    def test_functional_engine_fix_records_evidence_without_claiming_timing(self):
        evidence = ("Only the error message changes", "Device loss shows the code", "Normal draw still works")
        result = self.check_merge("--functional", *evidence, expected=0)
        self.assertIn("FUNCTIONAL", result)
        self.assertNotIn("TIMING_CLEAR", result)
        for item in evidence:
            self.assertIn(item, result)

    def test_functional_review_needs_reason_outcome_and_control_and_cannot_mask_a_drive(self):
        for missing in range(3):
            evidence = ["Error handling only", "Rejection reported", "Success unchanged"]
            evidence[missing] = "   "
            with self.subTest(missing=missing):
                self.assertIn("HOLD", self.check_merge("--functional", *evidence))
        self.check_merge("--functional", "No speed claim", expected=2)
        self.check_merge("--functional", "Fix", "Works", "Control", "--drive", "drive", expected=2)

    def test_only_matched_current_builds_can_clear_timing(self):
        fixture(self.drive)
        self.check_merge("--drive", "drive")
        for stale in ({"base": self.head}, {"head": self.base}, {"B": "c" * 64}):
            self.record(self.drive, **stale)
            self.assertIn("HOLD", self.check_merge("--drive", "drive"))
        self.record(self.drive)
        self.assertIn("TIMING_CLEAR", self.check_merge("--drive", "drive", expected=0))

    def test_one_binary_cannot_clear_an_engine_fix_but_can_compare_a_launcher_setting(self):
        fixture(self.drive, cli=True, switch=True)
        change = {"B": "a" * 64, "variable": "JAXE_COPY_SLAB_REUSE"}
        self.record(self.drive, **change)
        self.assertIn("HOLD", self.check_merge("--drive", "drive"))
        self.base = self.head
        launcher = self.root / "release/jaxe.ps1"
        launcher.parent.mkdir()
        launcher.write_text("updated switch")
        self.git("add", "release/jaxe.ps1")
        self.git("commit", "-qm", "fix(launcher): apply the new switch")
        self.head = self.git("rev-parse", "HEAD")
        self.assertIn("HOLD", self.check_merge())
        self.record(self.drive, **change)
        self.assertIn("TIMING_CLEAR", self.check_merge("--drive", "drive", expected=0))

    def test_one_good_route_cannot_hide_missing_runs_or_a_regression(self):
        fixture(self.drive)
        self.record(self.drive)
        cases = (("flat", 4, "REVIEW"), ("fps", 8, "fps"), ("tail", 8, "p99_ms"), ("freeze", 8, "h500"))
        for name, count, reason in cases:
            with self.subTest(name=name):
                other = self.root / name
                other.mkdir()
                fixture(other, mode=name, runs=count)
                self.record(other)
                result = self.check_merge("--drive", "drive", "--drive", name)
                self.assertIn("HOLD", result)
                self.assertIn(reason, result)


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

    def test_viewport_check_excludes_frozen_or_missing_views_and_accepts_legacy(self):
        fixture(self.root)
        log = (self.root / "A1" / "tp-log.txt").read_text()
        done = "drive benchmark done"
        legacy = gate.lap(log, done)
        current = log + "viewport check required route_blake3=fixture\n"
        for suffix in ["", "viewport check invalid stalled=true", "viewport check invalid missing=50"]:
            with self.assertRaisesRegex(ValueError, "viewport"):
                gate.lap(current + suffix, done)
        self.assertEqual(legacy, gate.lap(current + "viewport check pass samples=50", done))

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
