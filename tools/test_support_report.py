"""Functional fixtures for the offline hardware support report."""
import io
import unittest
import zipfile

from support_report import reports


START = "2025-01-02T03:04:05.900000Z"
KEY = "20250102-030400"


def archive(log, timeline=True, settings=None):
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w") as bundle:
        bundle.writestr(f"run-{KEY}.log.err", log)
        if timeline:
            bundle.writestr(f"timeline-{KEY}.txt", f"{START}  boot first_scene")
        if settings is not None:
            bundle.writestr(f"settings-{KEY}.txt", settings)
        bundle.writestr("settings.ini", "not part of the output")
    return stream


class Report(unittest.TestCase):
    def test_exact_timestamp_and_distinct_job_and_status_counts(self):
        data = reports(archive(f"""2025-01-02T03:04:05.010Z storage waits reads=30 over_100ms=29 over_250ms=15
{START} stream scheduling fifo=true guard=false cooperate=false
{START} 5 size-segregated pools (top block 32 MB)
{START} storage waits reads=3 over_100ms=2 over_250ms=1
{START} storage waits reads=1 over_100ms=0 over_250ms=0
{START} slow storage request total_ms=300.0 queue_ms=291.3
{START} own memory in use 7900 of a budget of 7100
2025-01-02T03:04:06.900000Z automatic memory pressure changed size=8 level=4
"""))[KEY]
        self.assertEqual(data["status_completions"], 4)
        self.assertEqual(data["over_250ms_percent"], 25)
        self.assertEqual(data["slow_examples"], 1)
        self.assertEqual(data["queue_dominated_examples"], 1)
        self.assertEqual(data["over_budget_samples"], 1)
        self.assertEqual(data["first_emergency_event_s"], 1)
        self.assertEqual(data["settings"]["guard"], "false")
        self.assertEqual(data["settings"]["compact_top_mib"], 32)

    def test_records_actual_workers_and_transitions_without_copying_log_text(self):
        data = reports(archive(f"""private path
{START} dstorage: workers workers=2
{START} audio decoder: commands run on sound threads of ours (JAXE_APU_WORKERS) asked=2 started=1
{START} audio convolution pool workers=0
{START} support pack texture pools active=false
{START} support pack RAM: adaptive idle mip buffer release
{START} support pack RAM: idle mip retention paused=true released=1048576
{START} support pack RAM: idle mip retention paused=false released=0
"""))[KEY]
        self.assertEqual(data["settings"], {
            "workers": 2, "apu_requested": 2, "apu_started": 1, "dsp_started": 0,
            "texture_trial": False, "ram_trial": True,
        })
        self.assertEqual(data["ram_pauses_session"], 1)
        self.assertEqual(data["ram_resumes_session"], 1)
        self.assertEqual(data["ram_bytes_released_at_transitions"], 1048576)
        self.assertNotIn("private path", str(data))

    def test_launch_settings_are_separate_from_runtime_and_private_fields_stay_out(self):
        data = reports(archive(f'''{START} upscaler: the title made its FidelityFX context upscaler="FSR"
{START} XeSS frame generation: status over the last 5 s reported_enabled=0
{START} XeSS frame generation: status over the last 5 s reported_enabled=1''', settings="""game: lod_scale = 0.25
game: frame_generation = off
JAXE_UPSCALER=fsr
JAXE_XESS_FG=3
JAXE_CROWD_DENSITY=10
JAXE_TRAFFIC_DENSITY=private
game: texture_detail = private
JAXE_OTHER=private"""))[KEY]
        self.assertEqual(data["launch"]["game: lod_scale"], "0.25")
        self.assertEqual(data["launch"]["game: frame_generation"], "off")
        self.assertEqual(data["launch"]["JAXE_XESS_FG"], "3")
        self.assertEqual(data["launch"]["JAXE_CROWD_DENSITY"], 10)
        self.assertEqual(data["settings"]["last_upscaler_context"], "FSR")
        self.assertEqual(data["xefg_enabled_reports"], 1)
        self.assertEqual(data["xefg_disabled_reports"], 1)
        self.assertNotIn("private", str(data))

    def test_missing_data_is_not_a_zero_cost_run(self):
        data = reports(archive(""))[KEY]
        self.assertIsNone(data["over_250ms_percent"])
        self.assertIsNone(data["over_budget_samples"])
        self.assertIsNone(data["first_emergency_event_s"])
        with self.assertRaises(ValueError):
            reports(archive("", timeline=False))
        with self.assertRaises(ValueError):
            reports(archive(f"{START} storage waits reads=2 over_100ms=2"))


if __name__ == "__main__":
    unittest.main()
