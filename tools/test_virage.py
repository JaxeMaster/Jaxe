import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import virage as vi


def fixture(extra=None):
    stem = "virage-v1.2.3-headless-win-x64"
    files = {"VIrage.asi": b"sample", "VIrage.ini": b"ini", "tracks/portwatch-short.toml": b"city",
             "tracks/virage-reference.toml": b"full", "unrelated.exe": b"no"}
    files.update(extra or {})
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as archive:
        for path, content in files.items():
            archive.writestr(stem + "/mods/" + path, content)
    name = stem + ".zip"
    data = {name: buf.getvalue(), "SHA256SUMS": (vi.digest(buf.getvalue()) + "  " + name + "\n").encode()}
    meta = dict(id=555, tag_name="v1.2.3", draft=False, prerelease=False,
                body="| VIrage.asi | headless zip | " + vi.digest(b"sample") + " |",
                assets=[dict(name=k, size=len(v), digest="sha256:" + vi.digest(v)) for k, v in data.items()])

    def gh(*args):
        if args[0] == "api":
            return json.dumps(meta).encode()
        return data[args[args.index("--pattern") + 1]]
    return gh, meta, data


class TestVirage(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.series = self.root / "series"
        self.arm = self.series / "A"
        gh, self.meta, self.data = fixture()
        stub = patch.object(vi, "gh", side_effect=gh)
        self.gh = stub.start()
        self.addCleanup(stub.stop)

    def test_latest_then_fixed_across_arms(self):
        vi.prepare(self.series, "short")
        self.assertTrue(self.gh.call_args_list[0].args[1].endswith("/releases/latest"))
        meta, files = vi.load_series(self.series)
        self.assertEqual(meta["tag"], "v1.2.3")
        self.assertNotIn("unrelated.exe", files)
        with self.assertRaises(ValueError):
            vi.prepare(self.series, "full")
        self.assertEqual(vi.load_series(self.series)[0], meta)

    def test_reject_changed_download_or_wrong_published_hash(self):
        self.data["SHA256SUMS"] = b"bad"
        with self.assertRaises(ValueError):
            vi.prepare(self.series, "short")
        self.assertFalse(self.series.exists())
        gh, meta, _ = fixture()
        self.gh.side_effect = gh
        meta["body"] = meta["body"].replace(vi.digest(b"sample"), "0" * 64)
        with self.assertRaises(ValueError):
            vi.prepare(self.series, "short")

    def test_reject_prerelease_and_unsafe_tracks(self):
        self.meta["prerelease"] = True
        with self.assertRaises(ValueError):
            vi.prepare(self.series, "short")
        for path in ("tracks/../escape.toml", "tracks/zones/link.dll", "tracks/C:bad.toml"):
            self.gh.side_effect = fixture({path: b"bad"})[0]
            with self.assertRaises(ValueError):
                vi.prepare(self.series, "short")

    def test_changed_series_rejected(self):
        vi.prepare(self.series, "full")
        (self.series / "headless.zip").write_bytes(b"bad")
        with self.assertRaises(ValueError):
            vi.load_series(self.series)

    def test_clean_environment_and_single_camera(self):
        with patch.dict(os.environ, {"VIRAGE_LABEL": "outside", "JAXE_DRIVE_BENCH": "1",
                                     "BENCHFLIGHT_AUTO": "1", "GH_TOKEN": "private"}):
            env = vi.settings(self.arm, {}, "full")
        self.assertEqual(env["VIRAGE_ROUTE"], r"tracks\virage-reference.toml")
        self.assertEqual(env["JAXE_PRELOAD_THREADS"], "24")
        self.assertEqual(env["JAXE_FRAME_RATE"], "0")
        for key in ("VIRAGE_LABEL", "JAXE_DRIVE_BENCH", "BENCHFLIGHT_AUTO", "GH_TOKEN"):
            self.assertNotIn(key, env)
        for key in ("JAXE_DRIVE_SPEED", "JAXE_DATA_DIR", "JAXE_VSYNC", "PATH"):
            with self.assertRaises(ValueError):
                vi.settings(self.arm, {key: "1"}, "short")

    def test_refuse_other_mods_before_launch(self):
        vi.prepare(self.series, "short")
        for file in ("data/save", "cache/file", "bin/jaxe.exe", "bin/mods/unrelated.asi"):
            dest = self.arm / file
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(b"original")
        with self.assertRaisesRegex(ValueError, "Unexpected existing path"):
            vi.run(self.series, self.arm, Path(__file__))
        self.assertEqual(dest.read_bytes(), b"original")
        self.assertFalse((self.arm / "mods").exists())

    def test_validate_only_the_complete_measured_pass(self):
        vi.prepare(self.series, "short")
        out = self.arm / "mods/VIrage/results/session"
        out.mkdir(parents=True)
        meta = vi.read_json(self.series / "series.json")
        vi.write_json(self.arm / "launch.json", {"series": meta, "engine": "e" * 64})
        vi.write_json(self.arm / "exit.json", {"returncode": 0})
        (self.arm / "engine.log").write_text("host pipeline workers: started workers=24\n"
                                           "frame interval: asked by the title 16.67 interval=1ms\n")
        frames = b"frame_idx,dt_ms\n0,15\n1,52\n"
        flight = b"route"
        (out / "city.flight").write_bytes(flight)
        doc = dict(schema="virage.run", schema_version=1, valid=True, is_warmup_run=False,
                   measurement=dict(frame_source="native_engine_frames", frame_generation_counted=False),
                   frames=2, duration_s=.067, avg_fps=29.85, p95_ms=52, p99_ms=52, p99_9_ms=52,
                   worst_ms=52, hitches_50ms=1, hitches_100ms=0, streaming_pauses=0,
                   suspected_cold_cache=False, suspected_fps_cap=None, mod=dict(version="1.2.3"),
                   background=dict(system_cleanliness="CLEAN"), story_intro="not_running",
                   vram_peak_mb=8000, frame_generation=dict(fg_detected=False),
                   settings=dict(status="ok", end_status="ok", changed_during_run=[],
                                 fingerprint="s", fingerprint_short="s"),
                   integrity=dict(csv_sha256=vi.digest(frames), route_sha256=vi.digest(flight),
                                  mod_sha256=vi.digest(b"sample"), port_binary_sha256="e" * 64),
                   route=dict(name="vice-city-downtown-1-day-night", sha256=vi.digest(flight)))
        (out / "run_01.csv").write_bytes(frames)
        result = out / "run_01.json"
        vi.write_json(result, doc)
        self.assertEqual(vi.inspect_arm(self.series, self.arm)[0]["hitches_50ms"], 1)
        for key, value in (("valid", False), ("is_warmup_run", True), ("frames", 0),
                           ("frames", 3), ("hitches_50ms", 0), ("worst_ms", 45), ("avg_fps", 60)):
            result.write_text(json.dumps({**doc, key: value}))
            with self.assertRaises(ValueError):
                vi.inspect_arm(self.series, self.arm)
        result.write_text(json.dumps(doc))
        (out / "run_01.csv").write_bytes(frames.replace(b"52", b"42"))
        with self.assertRaisesRegex(ValueError, "checksum"):
            vi.inspect_arm(self.series, self.arm)


if __name__ == "__main__":
    unittest.main()
