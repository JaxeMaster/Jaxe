import contextlib
import io
import json
import unittest

from inspect_lighting import allocation_events, guard_events, regional_events, irradiance_writers, irradiance_sources, irradiance_pair, irradiance_events, injection_events, edge_events, bursts, report_burst, summarize, history_events, probe_flow


class AllocationTests(unittest.TestCase):
    def sample(self, shader, dispatch, limit, first=0, table=37):
        return (f'A AMD irradiance allocation frame=10 tag="{shader}_d{dispatch}_buf{table}_off0_cb_buf8_off64" '
                f'requests=32335 selected=0 source_limit={limit} after=[32335, 0, 0, 0, {first}, 0, 0, 0, 0]')

    def test_limit_zero_and_out_of_order_retirement(self):
        rows = list(allocation_events([
            self.sample("29cb081b31c4db70", 3, "None"),
            self.sample("5ff1c28eb25904c0", 2, "Some(0)"),
            self.sample("29cb081b31c4db70", 4, "None"),
            self.sample("7f29f243f0128590", 1, "Some(0)"),
            "A AMD lighting: candidate context middle=10 dark=22",
        ]))
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["check"], "source limits agree")
        self.assertEqual(rows[0]["schedule_calls"], 2)
        self.assertFalse(rows[0]["schedule_changed_first"])
        self.assertEqual(rows[0]["dark"], "22")

    def test_incomplete_or_unrelated_samples_never_infer_zero(self):
        rows = list(allocation_events([
            self.sample("7f29f243f0128590", 1, "None"),
            self.sample("5ff1c28eb25904c0", 2, "Some(0)", table=38),
            self.sample("29cb081b31c4db70", 3, "None")[:38],
        ]))
        self.assertEqual([r["check"] for r in rows], ["unknown", "unknown"])
        self.assertIsNone(rows[0]["allocator_limit"])
        self.assertIsNone(rows[1]["selected"])

    def test_allocator_disagreement_and_duplicate_dispatches(self):
        a = self.sample("7f29f243f0128590", 1, "Some(32768)")
        u = self.sample("5ff1c28eb25904c0", 2, "Some(0)")
        self.assertEqual(next(allocation_events([a, u]))["check"], "allocator differs from source")
        self.assertEqual(next(allocation_events([a, u, a.replace("_d1_", "_d9_")]))["check"], "ambiguous")


class GuardTests(unittest.TestCase):
    def test_join_by_frame_even_when_out_of_order(self):
        rows = list(guard_events([
            "A AMD lighting: candidate context middle=12 lag=30 dark=5 bright=1 moving=false motion_sampled=true",
            "B AMD irradiance guard: split detected and pixels changed frame=11 first=0 second=985 detected=1 eligible=0 diffuse=0 specular=0 transmission=0",
            "C AMD irradiance guard: split detected and pixels changed frame=12 first=7 second=900 detected=1 eligible=66 diffuse=12 specular=9 transmission=0",
            "D AMD lighting: possible flicker in rendered frame frame=12 lag=1 dark=2 bright=0",
            "E AMD irradiance guard: GPU totals detected=2 diffuse=12",
        ]))
        self.assertEqual(len(rows), 2)
        no_change, changed = rows
        self.assertEqual(no_change["intervention"], "no change")
        self.assertIsNone(no_change["dark"])
        self.assertEqual(changed["intervention"], "changed")
        self.assertEqual((changed["dark"], changed["lag"], changed["diffuse"]), (5, 30, 12))
        self.assertEqual(changed["motion_sampled"], "true")

    def test_partial_log_does_not_invent_zero(self):
        row, = guard_events([
            "A AMD lighting: possible flicker in rendered frame frame=2 lag=4 dark=10 bright=0",
            "B AMD irradiance guard: split detected and pixels changed frame=2 first=1 second=803 detected=1",
        ])
        self.assertEqual(row["intervention"], "unknown")
        self.assertIsNone(row["diffuse"])


class InjectionTests(unittest.TestCase):
    def test_injection_deltas_and_missing_counts(self):
        line = ('2026-12-16T17:00:00Z INFO AMD probe injection: stationary FSR input dip frame=900 '
                'before={"injected": 0.6, "fsr_in": 0.95} '
                'during={"fsr_in": 0.8, "changed": 0, "rt_view1_pinned": 2.0} '
                'after={"injected": 0.3, "fsr_in": 1.05}')
        row, = injection_events([line[:-5], line, "other"])
        self.assertEqual(row["fsr_in_delta_pct"], -20.0)
        self.assertIsNone(row["injected_delta_pct"])
        self.assertEqual(row["during_changed"], 0)
        self.assertEqual(row["during_rt_view1_pinned"], 2)
        self.assertIsNone(row["after_rt_view1_pinned"])


    def test_irradiance_does_not_invent_missing_dispatches(self):
        line = ('2026-12-16T17:00:00Z INFO AMD probe injection: stationary FSR input dip frame=900 '
                'before={"picture": 0.6} during={"picture": 0.4} after={"picture": 0.6}')
        row, = irradiance_events(io.StringIO(line))
        self.assertEqual(row["picture_delta_pct"], -33.333)
        self.assertIsNone(row["total_ratio"])
        self.assertIsNone(row["views_same_frame"])

    def test_irradiance_pair_uses_submission_order_and_checks_execution(self):
        row = dict(commands={}, samples={})
        for seq, ident, groups in [(2, 1, 1042), (1, 9, 7)]:
            k = f"f607780aa8e502d0_dispatch{ident}"
            row["commands"][f"s001_op{seq:04}_{k}_indirect"] = 1
            for axis, n in zip("xyz", [groups, 1, 1]):
                row["samples"][f"probe_args_{k}_{axis}"] = n
            row["samples"][f"probe_exec_{k}_cs_invocations"] = groups * 32
        self.assertEqual(irradiance_pair(row), (7, 1042))
        row["samples"][f"probe_exec_{k}_cs_invocations"] = 0
        self.assertIsNone(irradiance_pair(row))


    def test_writer_and_count_by_range_selector_and_submission(self):
        row = dict(samples={}, commands={}, fingerprints={})
        for i in [1, 2]:
            row["commands"][f"s001_op000{i}_f607780aa8e502d0_dispatch{i}_indirect_argsbuf7_off{i}2_selector16"] = 1
        name = "probe_irradiance_f607780aa8e502d0_dispatch1_t1+2_buf5_off0_len68_word_nonzero_in_count"
        row["samples"][name + "0"] = 90
        row["samples"][name + "16"] = 333
        row["samples"]["probe_args_f607780aa8e502d0_dispatch1_x"] = 3
        for seq, ident in [(0, 3), (3, 5)]:
            row["commands"][f"s001_op000{seq}_ab15_dispatch{ident}_direct"] = 1
            base = f"probe_writer_ab15_dispatch{ident}_t1+3_buf7_off12_len12_word_nonzero_"
            row["fingerprints"][base + "before"] = 77
            row["fingerprints"][base + "out"] = 79
            row["samples"][base + "before_word0"] = 0
            row["samples"][base + "out_word0"] = ident
        r = irradiance_sources(row)
        self.assertEqual((r["first_count"], r["first_writer_x"], r["first_writer_changed"]), (333, 3, 1))
        self.assertIsNone(r["second_count"])
        self.assertIsNone(r["second_writer"])
        row["commands"]["overflow"] = 1
        self.assertIsNone(irradiance_pair(row))
        self.assertIsNone(irradiance_sources(row)["first_writer"])


    def test_rolling_rows_keep_exact_fingerprints_and_submitted_commands(self):
        line = ('time AMD lighting: rolling sample middle=20 frame=23 row=Frame { chain: {}, '
                'commands: {"s001_op0005": 1}, light_samples: {"probe_entry": '
                '(15657235899933806145, 0.33333334)}, picture: Some(0.125), values: {}, failed: {} }')
        self.assertFalse(list(bursts([line])))
        (_, _, rows), = bursts([line], all_rolling=True)
        self.assertEqual(rows[23]["commands"], {"s001_op0005": 1})
        self.assertEqual(rows[23]["fingerprints"]["probe_entry"], 15657235899933806145)
        self.assertEqual(rows[23]["samples"]["picture"], 0.125)

    def test_regional_uses_declared_lag_and_preserves_readback_gaps(self):
        context = ("time AMD lighting: candidate context middle=80 lag=4 dark=7 bright=1 "
                   "moving=false motion_sampled=true resets=[] failures=[]\n")
        lines = [context, context.replace("middle=80", "middle=99").replace("moving=false", "moving=true")]
        for n, value in [(76, 0.5), (79, 0.2), (80, 0.4), (81, 0.2), (84, 0.5)]:
            lines.append(f"time AMD lighting: rolling sample middle=80 frame={n} row=Frame {{ "
                         f"chain: {{}}, picture: Some({value}), values: {{}}, failed: {{}} }}\n")
        event, = regional_events(io.StringIO("".join(lines)))
        self.assertEqual(event["picture_delta_pct"], -20.0)
        self.assertIsNone(event["during_first"])
        self.assertIsNone(event["fsr_in_delta_pct"])
        event, = regional_events(io.StringIO("".join(lines[:-1])))
        self.assertIsNone(event["picture_delta_pct"])

    def test_writer_export_keeps_zero_counts_and_unavailable_data_distinct(self):
        commands, samples = {}, {}
        for ident, count, groups in [(1, 33, 2), (2, 0, 0)]:
            k = f"f607780aa8e502d0_dispatch{ident}"
            commands[f"s001_op000{ident}_{k}_indirect_argsbuf7_off12_selector15"] = 1
            samples[f"probe_irradiance_{k}_t1+2_buf5_off0_len88_word_nonzero_in_count15"] = count
            for axis, n in zip("xyz", [groups, 1, 1]):
                samples[f"probe_args_{k}_{axis}"] = n
            samples[f"probe_exec_{k}_cs_invocations"] = groups * 32

        def observation():
            line = (f"time AMD probe chain: dark burst middle=8 frame=8 recorded={{}} failed={{}} "
                    f"commands={json.dumps(commands)} samples={json.dumps(samples)}")
            return next(irradiance_writers([line]))

        self.assertEqual(observation()["rounded_match"], 1)
        samples[f"probe_irradiance_{k}_t1+2_buf5_off0_len88_word_nonzero_in_count15"] = 1
        self.assertEqual(observation()["rounded_match"], 0)
        del samples[f"probe_exec_{k}_cs_invocations"]
        self.assertIsNone(observation()["rounded_match"])

    def test_writer_requires_actual_x_change_matching_consumed_argument(self):
        row = dict(commands={}, samples={}, fingerprints={})
        for i in [3, 4]:
            row["commands"][f"s001_op000{i}_f607780aa8e502d0_dispatch{i}_indirect_argsbuf7_off12"] = 1
        for seq, shader in [(1, "abcd"), (2, "eeee")]:
            row["commands"][f"s001_op000{seq}_{shader}_dispatch{seq}_direct"] = 1
            base = f"probe_writer_{shader}_dispatch{seq}_t1+3_buf7_off12_len12_word_nonzero_"
            row["fingerprints"][base + "before"] = 1 if seq == 1 else 2
            row["fingerprints"][base + "out"] = 2
            row["samples"][base + "before_word0"] = 0 if seq == 1 else 88
            row["samples"][base + "out_word0"] = 88
        row["samples"]["probe_args_f607780aa8e502d0_dispatch3_x"] = 88
        row["samples"]["probe_args_f607780aa8e502d0_dispatch4_x"] = 89
        self.assertEqual(irradiance_sources(row)["first_writer"], "abcd")
        self.assertIsNone(irradiance_sources(row)["second_writer"])
        row["fingerprints"][base + "before"] = 3  # only Y or Z changed
        self.assertIsNone(irradiance_sources(row)["first_writer"])
        del row["fingerprints"][base + "before"]
        self.assertIsNone(irradiance_sources(row)["first_writer"])


class EdgeTests(unittest.TestCase):
    def test_partial_coverage_and_real_zero(self):
        line = ("2026-12-16T16:30:45.123Z INFO AMD edges: old-edge residuals frame=900 "
                "candidate=true dip=false drop=Some(-0.02) gi_reuse=None gi=None "
                "reactive=Some(0) transparency=None reflection=None "
                "fsr=Some(Counts { eligible: 41, bright: 0, dark: 12, revealed: 3, "
                "checked_depth: 8, depth_mismatch: 2, mask_samples: 0, reactive: 0, transparency: 0 })")
        event, = edge_events(["other", line])
        self.assertEqual((event["frame"], event["drop"], event["gi_reuse"]), ("900", "-0.02", ""))
        self.assertEqual((event["gi_bright"], event["fsr_bright"], event["fsr_dark"]), ("", "0", "12"))
        self.assertEqual((event["reactive"], event["transparency"]), ("0", ""))


def sample(frame, sec, value):
    inputs = {"probe_trace_f22_t1+11_record_nonzero_out": value,
              "atlas_writer_8cb_mip1_out": 0.2, "fsr_in": 0.5}
    return (f"2026-12-16T11:37:{sec}.123Z INFO jaxe_gpu::lighting_probe: "
            f"AMD probe chain: dark burst middle=81 frame={frame} "
            'recorded={"trace_bound": 1} failed={"skipped": 1} '
            f"samples={json.dumps(inputs)}")


def report(lines):
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        for burst in bursts(lines):
            report_burst(*burst)
    return out.getvalue()


class ProbeReport(unittest.TestCase):
    def test_correlated_volume_and_filter(self):
        def row(n, empty, output):
            values = {"reflection_filter_ran": 1, "reflection_filter_candidates": 8,
                      "reflection_filter_rejected": 5, "reflection_filter_clamped": 3,
                      "tile_lights_slice2_empty": empty,
                      "reflection_spatial_std_t1+8_fmt26_32x16_view26_in": 1,
                      "reflection_spatial_std_t1+9_fmt26_64x32_view26_out": output}
            return sample(n, 19, 1).split("samples=")[0] + "samples=" + json.dumps(values)
        text = report([row(80, 0.1, 1), row(81, 0.4, 0.5)])
        self.assertIn("tile_lights_slice2_empty +30.0%", text)
        self.assertIn("ran/candidates/rejected/clamped 1 8 5 3", text)
        self.assertIn("input +0.0% output -50.0%", text)
        self.assertIn("scaled spatial input", text)

    def test_dip_without_history_loss_requires_two_quiet_neighbors(self):
        def row(n, light, **other):
            values = dict(fsr_in=light, motion_px=0, history_reset=0)
            values.update(other)
            header = sample(n, 19, 1).split("samples=")[0].replace('failed={"skipped": 1}', 'failed={}')
            return header + "samples=" + json.dumps(values)
        clip = [row(80, 1), row(81, .5), row(82, .9)]
        self.assertFalse(list(history_events(clip)))
        dips = list(history_events(clip + clip, dips=True))
        self.assertEqual(len(dips), 1)
        self.assertIsNone(dips[0]["reuse_pct"])
        self.assertEqual(dips[0]["fsr_in_delta_pct"], -50.)
        for last in [row(82, .55), row(82, 1, motion_px=2),
                     row(82, 1, history_reset=1), row(83, 1)]:
            self.assertFalse(list(history_events(clip[:2] + [last], dips=True)))

    def test_probe_flow_uses_ranges_and_distinguishes_unknown(self):
        def name(stage, slot, buf, side):
            return f"probe_{stage}_t{slot}_buf{buf}_off0_len17360_word_nonzero_{side}"

        # The second filter is recorded first. The resource flow determines order.
        second = "response_51b2cf55e244b3f5_dispatch19"
        first = "response_51b2cf55e244b3f5_dispatch20"
        source = "filter_8cb27ccf2d50c606_dispatch18"
        final = name("gather_940c2635dc1312f4", "0+46", 2, "in")
        hashes = {
            name("inject_6bb493a39685ddcc_dispatch17", "1+11", 2, "out"): 0,
            name(source, "1+10", 2, "before"): 0,
            name(source, "1+10", 2, "out"): 11,
            name(second, "1+1", 1, "in"): 12,
            name(second, "1+2", 2, "out"): 13,
            name(first, "1+1", 2, "in"): 11,
            name(first, "1+2", 1, "out"): 12,
            name("gather_2dc364df5d3278b8", "0+46", 2, "in"): 13,
            final: 13,
        }
        row = dict(samples={k: v / 100 for k, v in hashes.items()}, fingerprints=hashes)
        result = probe_flow(row)
        self.assertEqual(result["response1_words"], .12)
        self.assertEqual(result["response2_words"], .13)
        self.assertEqual(result["buffer_links_checked"], 5)
        self.assertEqual(result["buffer_link_mismatches"], 0)
        hashes[final] = 15
        self.assertEqual(probe_flow(row)["buffer_link_mismatches"], 1)
        del hashes[final]
        self.assertEqual(probe_flow(row)["buffer_links_checked"], 4)
        self.assertEqual(probe_flow(row)["buffer_link_mismatches"], 0)
        row["samples"][name(first.replace("20", "30"), "1+1", 2, "in")] = .11
        self.assertIsNone(probe_flow(row)["response1_words"])

    def test_response_dispatches_are_distinct(self):
        values = {}
        for number in (18, 19):
            key = f"probe_response_51b2_dispatch{number}_t1+2_word_nonzero"
            values[key + "_before"] = 0.25
            values[key + "_out"] = 0.5
        text = report([sample(81, 19, 1).split("samples=")[0] + "samples=" + json.dumps(values)])
        for number in (18, 19):
            self.assertIn(f"response dispatch {number} nonzero words 25.0% -> 50.0%", text)


    def test_rolling_candidate_does_not_replace_a_burst(self):
        line = ('AMD lighting: rolling sample middle=81 frame=81 changes={} writes={} '
                'row=Frame { chain: {}, values: {"fsr_in": 0.1}, failed: {} }')
        self.assertIn("rolling candidate", report([line]))
        self.assertIn("dark burst", report([sample(81, 19, 1), line]))

    def test_rolling_merges_gather_in_both_orders_without_losing_zero(self):
        line = ('AMD lighting: rolling sample middle=81 frame=81 changes={} writes={} '
                'row=Frame { chain: {}, values: {"fsr_in": 0.1, "fg_diffuse_x": 0.0}, failed: {"f": 1} }')
        burst = sample(81, 19, 1)
        for lines in ([burst, line], [line, burst]):
            row = next(bursts(lines))[2][81]
            self.assertEqual(row["samples"]["fsr_in"], 0.5)
            self.assertEqual(row["samples"]["fg_diffuse_x"], 0)
            self.assertEqual(row["failed"], {"f": 1, "skipped": 1})
            self.assertFalse(row.get("rolling"))

    def test_writer_and_response_follow_submit_order_with_equal_occupancy(self):
        buf = "buf27_off8_len17360_word_nonzero"
        dest = "buf31_off0_len17360_word_nonzero"
        start = "probe_inject_6bb_dispatch9_t1+11_" + buf + "_out"
        writer = "probe_filter_8cb_dispatch8_t1+10_" + buf
        response = "probe_response_51b_dispatch7_t1+"
        inputs = {start: 0.25, writer+"_before": 0.25, writer+"_out": 0.25,
                  response+"1_"+buf+"_in": 0.25,
                  response+"2_"+dest+"_before": 0.5, response+"2_"+dest+"_out": 0.75}
        fp = dict(zip(inputs, (12, 12, 53, 53, 54, 55)))
        commands = {f"s00{i}_dispatch{d}_direct_1x1x1": 1 for i,d in enumerate((9,8,7))}
        text = report([sample(81, 19, 1).split("samples=")[0] +
                       f"commands={json.dumps(commands)} fingerprints={json.dumps(fp)} samples={json.dumps(inputs)}"])
        self.assertIn("probe_filter_8cb_dispatch8 buf27_off8_len17360 changed during pass True", text)
        self.assertIn("probe_filter_8cb_dispatch8 -> probe_response_51b_dispatch7 input", text)
        self.assertIn("source -> output 25.0% -> 75.0%", text)
        self.assertIn("nonzero words 50.0% -> 75.0%", text)
        self.assertIn("fingerprint changed False", text)

    def test_summary_deduplicates_bursts_and_uses_monitor_in_light_mode(self):
        lines = ["AMD lighting: sampled frames samples=200 busy=1 candidates=7",
                 sample(80, 19, 1), sample(81, 19, 1),
                 "40.0 fps, 25.0 ms/frame (0.0 ms on the GPU)",
                 "50.0 fps, 20.0 ms/frame (14.2 ms on the GPU)",
                 "AMD lighting: shader failures missed=3 pool_full=1 no_output=2 read_failed=0"]
        for mode, expected in (("", "Logged dark bursts 1 per 1000 sampled frames 5.00"),
                               (" severe=2 worst_dark=0.235", "Severe dark events 2 per 1000 sampled frames 10.00")):
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                summarize([lines[0]+mode, *lines[1:]])
            self.assertIn(expected, out.getvalue())
            self.assertIn("frame time 22.50 ms", out.getvalue())
            self.assertIn("GPU wait 14.20 ms over 1 timed reports", out.getvalue())
            self.assertIn("'no_output': 2", out.getvalue())

    def test_history_drop_deduplicates_and_preserves_unknown_guard(self):
        def row(n, count):
            prefix = "probe_stats_34fb51b8a0312e82_"
            values = {prefix+"active": 1000, prefix+"blended": count, "fsr_in": 0.5}
            return sample(n, 19, 1).split("samples=")[0] + "samples=" + json.dumps(values)
        lines = [row(80, 900), row(81, 11), row(82, 930)]
        events = list(history_events(lines + lines))
        self.assertEqual(len(events), 1)
        self.assertEqual(events[0]["reuse_pct"], 1.1)
        self.assertIsNone(events[0]["static_guarded"])
        self.assertEqual(events[0]["fsr_in_delta_pct"], 0)
        self.assertFalse(list(history_events([row(80, 900), row(82, 11)])))
        self.assertIsNone(events[0]["fg_940c_metadata_match"])
        fingerprints = {"fg_no_reservoir_940c2635dc1312f4_t1+11_fmt62_x_out": 0,
                        "fg_no_reservoir_2dc364df5d3278b8_t1+11_fmt62_x_out": 99,
                        "probe_temporal_34fb51b8a0312e82_t1+6_fmt62_x_in": 0}
        event = next(history_events([lines[0], lines[1]+" fingerprints="+json.dumps(fingerprints)]))
        self.assertEqual(event["fg_940c_metadata_match"], 1)
        self.assertEqual(event["fg_2dc3_metadata_match"], 0)

    def test_summary_separates_requested_and_executed(self):
        lines = ['AMD lighting: using instrumented shader hash="34fb51b8a0312e82"',
                 'AMD reflection filter GPU results samples=2 ran=2 clamped=3',
                 'AMD reflection filter GPU results samples=2 ran=1 clamped=7',
                 'AMD probe chain: dark burst middle=2 frame=2 samples={"probe_stats_34fb51b8a0312e82_active": 2, '
                 '"probe_exec_8cb27ccf2d50c606_dispatch17_cs_invocations": 256.0, '
                 '"probe_exec_f22a76fcb967ee59_dispatch16_cs_invocations": 0.0}']
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            summarize(lines)
        self.assertIn("shaders selected 34fb51b8a0312e82",out.getvalue())
        self.assertIn("snapshots available in bursts 34fb51b8a0312e82",out.getvalue())
        self.assertIn("invocations observed in bursts 8cb27ccf2d50c606",out.getvalue())
        self.assertIn("'clamped': 10",out.getvalue())
        self.assertNotIn("f22a76fcb967ee59",out.getvalue())

    def test_raw_planes_history_and_changed_tiles(self):
        key = "tile_lights_hash_out_slice2_zero"
        base = "probe_stats_34fb51b8a0312e82_"
        def row(n, x):
            v = {key: x, "fg_half_x_changed_tiles": 32769, base+"tested_taps": 8, base+"usable_taps": 6}
            return sample(n, 19, 1).split("samples=")[0] + "samples=" + json.dumps(v)
        text = report([row(80, 0.5),row(81, 0.25)])
        self.assertIn("zero-word change "+key+" -25.0%", text)
        self.assertIn("changed strips in tiles [0, 15]", text)
        self.assertIn("usable_taps/tested_taps 75.0%", text)

    def test_record_content_and_atlas(self):
        def row(n, value):
            return sample(n, 19, 1).replace("samples=", 'changes={"trace":[64,3,1,2,1]} writes={"mip3":1} samples=').replace(
                '"fsr_in":', f'"atlas_writer_17e736204a05a105_t1+4_mip3_out": {value}, "fsr_in":')
        text = report([row(80, 1), row(81, 0.6), row(82, 1)])
        self.assertIn("3/64 by word [1, 2, 1]", text)
        self.assertIn("during dispatch True mip3", text)
        self.assertIn("-40.0% atlas_writer", text)


    def test_zero_and_failed_binds_survive_across_seconds(self):
        text = report([sample(80, 19, 1), sample(81, 19, 0), sample(82, 20, 1)])
        self.assertEqual(text.count("dark burst"), 1)
        self.assertIn("1 / 0 / 1", text)
        self.assertIn("down 100.0%", text)
        self.assertIn("failed binds", text)

    def test_truncated_record_is_missing(self):
        text = report([sample(80, 19, 1), sample(81, 19, 0)[:-10]])
        self.assertIn("No trace record sample", text)
        self.assertIn("1 / ? / ?", text)
        self.assertNotIn("down ", text)

    def test_unstable_anchors_are_not_labeled(self):
        text = report([sample(80, 19, 1), sample(81, 19, 0), sample(82, 19, 0.5)])
        self.assertNotIn("down ", text)


if __name__ == "__main__":
    unittest.main()
