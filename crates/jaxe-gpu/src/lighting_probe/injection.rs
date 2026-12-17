//! Match the exact sampled suballocations at both ends of screen-probe tracing.
//! Packed hit records are compared as bytes, never interpreted as luminance.
use super::{Frame, History, history, record_changes, stats};
use std::collections::BTreeMap;

pub(crate) fn rt_view(frame: u64, view: u32, age: Option<u64>, pinned: bool, moved: bool) {
    history(|h| {
        let v = &mut h.frames.entry(frame).or_default().values;
        for (key, n) in [
            ("binds", 1),
            ("same_frame", u32::from(age == Some(0))),
            ("older", u32::from(age.is_some_and(|a| a > 0))),
            ("unknown", u32::from(age.is_none())),
            ("pinned", u32::from(pinned)),
            ("moved", u32::from(moved)),
        ] {
            *v.entry(format!("rt_view{view}_{key}")).or_default() += n as f32;
        }
    })
}

const TRACE: &str = "probe_trace_f22a76fcb967ee59_";
const MISS: &str = "pass_buffer_b48d48f8304e5bd3_";
const INJECT: &str = "probe_inject_6bb493a39685ddcc_";
fn unique<T>(mut iter: impl Iterator<Item = T>) -> Option<T> {
    let x = iter.next()?;
    iter.next().is_none().then_some(x)
}

fn transfer<'a, T>(
    map: &'a BTreeMap<String, T>,
    producer: &str,
    from: &str,
    to: &str,
    kind: &str,
) -> Option<(&'a T, &'a T)> {
    let (a, x) = unique(
        map.iter()
            .filter(|(k, _)| k.starts_with(producer) && k.contains(from) && k.ends_with("_out")),
    )?;
    let (b, y) = unique(
        map.iter()
            .filter(|(k, _)| k.starts_with(INJECT) && k.contains(to) && k.ends_with("_in")),
    )?;
    let source = a.split_once(from)?.1.strip_suffix("_out")?;
    let input = b.split_once(to)?.1.strip_suffix("_in")?;
    (source.starts_with("buf") && source.ends_with(kind) && source == input).then_some((x, y))
}

fn signal(row: &Frame, prefix: &str, suffix: &str) -> Option<f32> {
    unique(
        row.values
            .iter()
            .filter(|(k, _)| k.starts_with(prefix) && k.ends_with(suffix))
            .map(|(_, x)| *x),
    )
}

fn summary(row: &Frame) -> BTreeMap<&str, f32> {
    let mut m: BTreeMap<&str, f32> = row
        .values
        .iter()
        .filter(|(k, _)| k.starts_with("rt_view"))
        .map(|(k, x)| (k.as_str(), *x))
        .collect();
    for (label, prefix, suffix) in [
        ("inject_in57", "probe_inject_6bb493a39685ddcc_t0+57_", "_in"),
        (
            "inject_out13",
            "probe_inject_6bb493a39685ddcc_t1+13_",
            "_out",
        ),
        ("inject_in89", "probe_inject_6bb493a39685ddcc_t0+89_", "_in"),
        ("inject_in93", "probe_inject_6bb493a39685ddcc_t0+93_", "_in"),
        ("old_uav", "probe_inject_6bb493a39685ddcc_t1+14_", "_before"),
        ("injected", "probe_inject_6bb493a39685ddcc_t1+14_", "_out"),
        ("filter_in", "probe_filter_8cb27ccf2d50c606_t1+8_", "_in"),
        ("diffuse", "fg_diffuse_940c2635dc1312f4_", "_out"),
        ("transmission", "fg_spec2_940c2635dc1312f4_", "_out"),
        ("temporal", "probe_temporal_34fb51b8a0312e82_t1+22_", "_out"),
    ] {
        if let Some(x) = signal(row, prefix, suffix) {
            m.insert(label, x);
        }
    }
    for k in ["motion_px", "fsr_in", "fsr_out"] {
        if let Some(&v) = row.values.get(k) {
            m.insert(k, v);
        }
    }
    if let Some(x) = row.picture {
        m.insert("picture", x);
    }
    if let Some(x) = stats::reuse(row) {
        m.insert("reuse", x);
    }
    if let Some((a, b)) = transfer(&row.records, TRACE, "_t1+11_", "_t1+3_", "_record_nonzero")
        && let Some(counts) = record_changes(&a.0, &b.0)
    {
        for (k, v) in ["records", "changed", "word0", "word1", "word2"]
            .into_iter()
            .zip(counts)
        {
            m.insert(k, v as f32);
        }
    }
    // The miss pass produces both additional injection inputs. The trace
    // output at t1+12 can have the same size as t1+4 but a different backing.
    for (from, to, key) in [
        ("_t1+14_", "_t1+4_", "aux_hash_changed"),
        ("_t1+13_", "_t1+5_", "aux5_hash_changed"),
    ] {
        if let Some((a, b)) = transfer(&row.light_samples, MISS, from, to, "_word_nonzero") {
            m.insert(key, u8::from(a.0 != b.0) as f32);
        }
    }
    m
}

fn dip(rows: [&Frame; 3]) -> bool {
    if rows.iter().any(|r| {
        r.reset
            || r.ui.is_some()
            || !r.failed.is_empty()
            || !r
                .values
                .get("motion_px")
                .is_some_and(|v| (0.0..=0.25).contains(v))
    }) {
        return false;
    }
    let [Some(a), Some(b), Some(c)] = rows.map(|r| r.values.get("fsr_in").copied()) else {
        return false;
    };
    [a, b, c].iter().all(|v| v.is_finite() && *v > 0.0)
        && b <= a.min(c) * 0.95
        && rows[1].values.keys().any(|k| k.starts_with(INJECT))
}

pub(super) fn inspect(h: &mut History, now: u64) {
    // Use the same delay as the full monitor plus one frame for the right neighbour.
    let end = now.saturating_sub(19);
    if end <= h.injection_through {
        return;
    }
    let start = (h.injection_through + 1).max(end.saturating_sub(144));
    h.injection_through = end;
    for frame in start..=end {
        let [Some(a), Some(b), Some(c)] = [frame - 1, frame, frame + 1].map(|n| h.frames.get(&n))
        else {
            continue;
        };
        if !dip([a, b, c]) {
            continue;
        }
        let [before, during, after] = [a, b, c].map(summary);
        tracing::info!(
            frame,
            ?before,
            ?during,
            ?after,
            "AMD probe injection: stationary FSR input dip"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lighting_probe::RayRecords;

    fn sample(fsr: f32) -> Frame {
        let mut r = Frame::default();
        r.values.insert("motion_px".into(), 0.002);
        r.values.insert("fsr_in".into(), fsr);
        r.values.insert(
            format!("{INJECT}t1+14_fmt42_2048x272_view42_rgb9e5_mip0_out"),
            0.612,
        );
        r
    }

    #[test]
    fn compare_only_matching_record_slices_and_words() {
        let mut row = sample(0.9);
        let a = format!("{TRACE}t1+11_buf2781_off0_len13332480_record_nonzero_out");
        let b = format!("{INJECT}dispatch25_t1+3_buf2781_off0_len13332480_record_nonzero_in");
        let input = || RayRecords(vec![[1, 2, 3], [7, 4, 0]]);
        row.records
            .insert(a, RayRecords(vec![[1, 2, 3], [7, 3, 2]]));
        row.records.insert(b.clone(), input());
        let s = summary(&row);
        assert_eq!(
            (
                s["records"],
                s["changed"],
                s["word0"],
                s["word1"],
                s["word2"]
            ),
            (2., 1., 0., 1., 1.)
        );
        assert_eq!(s["injected"], 0.612);
        row.records
            .insert(b.replace("dispatch25", "dispatch26"), input());
        assert!(!summary(&row).contains_key("changed"));
        for other in [
            b.replace("off0", "off12"),
            b.replace("2781", "2782"),
            b.replace("13332480", "13332468"),
        ] {
            row.records.retain(|k, _| k.starts_with(TRACE));
            row.records.insert(other, input());
            assert!(!summary(&row).contains_key("changed"));
        }
    }

    #[test]
    fn auxiliary_buffer_hash_is_separate_from_ray_records() {
        let mut row = sample(1.);
        row.light_samples.insert(
            format!("{TRACE}t1+12_buf2_off0_len4096_word_nonzero_out"),
            (7, 0.2),
        );
        let b = format!("{INJECT}dispatch7_t1+4_buf2_off0_len4096_word_nonzero_in");
        row.light_samples.insert(b.clone(), (7, 0.2));
        assert!(!summary(&row).contains_key("aux_hash_changed"));
        row.light_samples.insert(
            format!("{MISS}t1+14_buf2_off0_len4096_word_nonzero_out"),
            (7, 0.2),
        );
        row.light_samples.insert(
            format!("{MISS}t1+13_buf3_off0_len2048_word_nonzero_out"),
            (17, 0.0),
        );
        row.light_samples.insert(
            format!("{INJECT}dispatch7_t1+5_buf3_off0_len2048_word_nonzero_in"),
            (32, 0.0),
        );
        assert_eq!(summary(&row)["aux5_hash_changed"], 1.);
        assert_eq!(summary(&row)["aux_hash_changed"], 0.);
        row.light_samples.insert(b, (42, 0.2));
        assert_eq!(summary(&row)["aux_hash_changed"], 1.);
    }

    #[test]
    fn detect_recovering_stationary_input_only() {
        let a = sample(1.);
        let mut b = sample(0.87);
        let c = sample(0.99);
        assert!(dip([&a, &b, &c]));
        assert!(!dip([&a, &b, &b]));
        assert!(!dip([&a, &sample(0.99), &c]));
        assert!(!dip([&a, &sample(f32::NAN), &c]));
        b.reset = true;
        assert!(!dip([&a, &b, &c]));
        b.reset = false;
        b.ui = Some("map");
        assert!(!dip([&a, &b, &c]));
        b.ui = None;
        b.values.insert("motion_px".into(), 1.);
        assert!(!dip([&a, &b, &c]));
        b.values.remove("motion_px");
        assert!(!dip([&a, &b, &c]));
    }
}
