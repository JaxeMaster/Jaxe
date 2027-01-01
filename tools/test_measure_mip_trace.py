"""Control cases for the mip flyby reader."""

import io
import unittest

from measure_mip_trace import Event, MS, read_trace, summarize


def trace(*extra):
    def row(lo, hi, tid, kind, value=0):
        base = 82_000 * MS
        return Event(base + int(lo * MS), base + int(hi * MS), tid, kind, value, 0)
    return sorted([
        row(-1, 0, 1, "Present"), row(16, 17, 1, "Present"),
        row(-2, 8, 2, "Wait", 7), row(7.99, 8.01, 3, "Release", 7),
        row(1, 1.5, 3, "FailedRelease", 7),
        row(1, 6, 3, "Residency"), row(1, 3, 3, "Virtual", 262144),
        row(5, 9, 3, "Fence"), row(0, 5, 4, "Heap", 65536),
        row(9, 10, 2, "Submit"), row(9.5, 9.6, 2, "Enqueue", 91),
        row(9.7, 16, 5, "Worker", 91), row(10, 15, 5, "Texture", 2050),
        *(row(*e) for e in extra),
    ])


class Assessment(unittest.TestCase):
    def test_clips_intervals_and_keeps_allocations_on_the_releasing_thread(self):
        info = summarize(trace())
        self.assertEqual(info["heavy_count"], 1)
        self.assertEqual(info["matched_allocation_median_ms"], 2)
        wait, = info["primary"]["waits"]
        self.assertEqual(wait["resume_us"], 10)
        self.assertEqual(wait["blocked_ms"], 8)
        self.assertEqual(wait["signaler"], 3)
        self.assertEqual(wait["signaler_ms"]["Heap"], 0)
        self.assertEqual(wait["signaler_ms"]["Fence"], 2.99)
        self.assertEqual(info["totals"]["Heap"]["bytes"], 65536)

    def test_two_possible_releases_prevent_attribution(self):
        info = summarize(trace((1, 2, 4, "Release", 7)))
        self.assertEqual(info["primary"]["waits"][0]["possible_releases"], 2)
        self.assertIsNone(info["matched_allocation_median_ms"])

    def test_a_crossing_or_missing_worker_never_becomes_a_match(self):
        report = summarize(trace((-1, 1, 5, "Texture", 0)))
        self.assertFalse(report["heavy"])
        self.assertEqual(report["primary"]["status"], "crossing")
        report = summarize([e for e in trace() if e.kind != "Worker"])
        self.assertEqual(report["heavy_with_unique_releases"], 0)

    def test_drained_rows_are_sorted_and_incomplete_traces_are_rejected(self):
        body = "start_ns,end_ns,thread,kind,value,cycles\n2,3,1,Heap,9,10\n0,1,2,Wait,6,0\n"
        rows = read_trace(io.StringIO(body + "# events=2 dropped=0\n"))
        self.assertEqual(rows[0].kind, "Wait")
        for footer in ["", "# events=3 dropped=0", "# events=2 dropped=1", "# events=2 dropped=0\nextra"]:
            with self.assertRaises(ValueError):
                read_trace(io.StringIO(body + footer))


if __name__ == "__main__":
    unittest.main()
