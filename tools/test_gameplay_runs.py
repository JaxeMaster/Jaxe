"""Offline fixtures for the unattended driver. No game, controller or GPU."""
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import gameplay_runs as runs

# Python reads a script named "run" in the independent working directory.
FAKE = """
import csv
from pathlib import Path
import os
import sys
assert sys.argv[sys.argv.index("--") + 1:] == ["-skipToIIS"]
e = os.environ
assert e["JAXE_PRELOAD_THREADS"] == "24"
assert e["JAXE_DRIVE_AUTO_EXIT"] == "1"
assert e["JAXE_DRIVE_SETTLE"] == "0"
assert e["JAXE_FRAME_RATE"] == "0"
for key in ("JAXE_VSYNC", "JAXE_BACKGROUND_FPS", "JAXE_LOADING_FPS", "JAXE_PAUSE_FPS"):
    assert e[key] == "0"
assert Path(e["JAXE_DATA_DIR"]).parent == Path.cwd()
assert "JAXE_ROTATE" not in e
seed = Path(e["JAXE_CACHE_DIR"])/"seed"
assert seed.read_text() == "clean"
seed.write_text("changed")
log = ["viewport check pass tracked=500 samples=500 missing=0 stalled=false",
       "detached=true camera mismatches=0"]
laps = int(e["JAXE_DRIVE_LAPS"])
with Path("logs/perf-one.csv").open("w", newline="") as f:
    w = csv.writer(f)
    w.writerow(["unix_ms","present_us","fps","shader_cache_misses","pipelines_making","ram_private_mb","vram_used_mb","window_foreground"])
    for i in range(laps):
        start = i * 15 + 1
        log += [f"lap {i+1} start unix={start}", f"settled lap {i+1} start={start+4} end={start+14}",
                f"lap {i+1} end unix={start+15}"]
        for n in range(start, start+15):
            w.writerow([n * 1000, " ".join(["20000"]*50), 50, 34, 0, 1000+i*70, 8000, 1])
Path(e["JAXE_DRIVE_DONE"]).write_text("drive benchmark done")
Path("tp-log.txt").write_text(chr(10).join(log))
print("frame rate: patched kind=SimRate rate=1000", file=sys.stderr)
print("frame interval: asked by the title asked=16.667ms interval=1ms", file=sys.stderr)
print("host pipeline workers: started workers=24 requested=24", file=sys.stderr)
print("title: ending (suspended)", file=sys.stderr)
if Path.cwd().name == "training":
    print("training profile flushed", file=sys.stderr)
"""


class GameplayRuns(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        args = self.args = SimpleNamespace(
            engine=Path(sys.executable), game=root/"game", config=root/"settings.json",
            seed_cache=root/"seed", seed_data=root/"data", work=root/"runs",
            route=root/"route", eval_route=root/"eval", console="series-x", laps=3,
            idle=10, timeout=30, mode="soak", name="fixture", profdata=None, checkpoints=None)
        saves = args.seed_data/"00000001"/"saves"
        saves.mkdir(parents=True)
        (saves/"file").write_text("example")
        args.seed_cache.mkdir()
        (args.seed_cache/"seed").write_text("clean")
        args.game.touch()
        args.config.write_text(json.dumps({
            "JAXE_ROTATE": "30,overlay", "JAXE_FRAME_RATE": "60", "JAXE_VSYNC": "1",
            "JAXE_BACKGROUND_FPS": "30", "JAXE_LOADING_FPS": "60", "JAXE_PAUSE_FPS": "30",
        }))
        args.route.write_text("0 10 5\n15 20 5\n30 25 5")
        args.eval_route.write_text("0 10 5\n15 30 5\n30 40 5")
        prepare = runs.prepare

        def substitute(folder, data, cache):
            prepare(folder, data, cache)
            (folder/"run").write_text(FAKE)

        substitute_patch = patch.object(runs, "prepare", substitute)
        substitute_patch.start()
        self.addCleanup(substitute_patch.stop)

    def test_isolated_soak_requires_each_idle_window_and_a_clean_exit(self):
        result = runs.execute(self.args)
        self.assertTrue(result["growth"]["ram_private_mb"]["investigate"])
        self.assertFalse(result["growth"]["vram_used_mb"]["investigate"])
        folder = self.args.work/"soak"
        self.assertEqual((self.args.seed_cache/"seed").read_text(), "clean")
        for path, old, new in (("logs/perf-one.csv",",8000,1",",8000,0"),
                               ("logs/perf-one.csv","window_foreground","unknown"),
                               ("tp-log.txt","settled lap 2", "lost lap 2"),
                               ("tp-log.txt","mismatches=0","mismatches=1"),
                               ("logs/perf-one.csv",",34,0,",",34,1,"),
                               ("stderr.log","suspended","timeout"),
                               ("stderr.log","rate=1000","rate=60"),
                               ("stderr.log","interval=1ms","interval=16.667ms"),
                               ("stderr.log","interval=1ms","interval=1ms\npresent: waits for the screen's refresh"),
                               ("stderr.log","workers=24","workers=12"),
                               ("done.txt","drive benchmark done","STOP")):
            file = folder/path
            previous = file.read_text()
            file.write_text(previous.replace(old, new))
            with self.assertRaises(ValueError, msg=path):
                runs.read_run(folder, 3, soak=True)
            file.write_text(previous)

    def test_pgo_keeps_training_out_of_matched_evaluation(self):
        self.args.mode = "pgo"
        with patch.object(runs, "check_profdata"), patch.object(runs, "build", return_value=self.args.engine) as build:
            reports = runs.execute(self.args)
        self.assertEqual([x.args[0] for x in build.call_args_list], ["Instrument", "Baseline", "Optimize"])
        self.assertEqual(reports["baseline"]["fps"], 50)
        self.assertEqual(reports["baseline"], reports["optimized"])
        self.assertNotEqual(reports["training"]["route_sha256"], reports["optimized"]["route_sha256"])
        with self.assertRaises(ValueError):
            runs.read_run(self.args.work/"baseline", 1, training=True)

    def test_no_training_starts_with_missing_profdata(self):
        self.args.mode = "pgo"
        self.args.profdata = self.args.work/"missing.exe"
        with self.assertRaisesRegex(ValueError, "profdata"):
            runs.execute(self.args)
        self.assertFalse(self.args.work.exists())

    def test_reordered_training_route_is_refused_before_any_build(self):
        self.args.mode = "pgo"
        self.args.eval_route.write_text("# same\n30 25 5\n0 10 5.0\n15 20 5\n")
        with self.assertRaisesRegex(ValueError, "unseen"):
            runs.execute(self.args)
        self.assertFalse(self.args.work.exists())


if __name__ == "__main__":
    unittest.main()
