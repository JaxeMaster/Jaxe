//! Optional shader-side measurements. A private monotonic counter buffer is
//! sampled on the GPU at both boundaries. Never reset it from the CPU.
use super::*;

static BOUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const SLOT: u32 = 606_785;
// Matches READ_BASE in each gather and the slots in the temporal shader.
const GATHER: usize = 24;
const HISTORY: usize = guard::WORDS + GATHER * 2;
const WORDS: usize = HISTORY + 20;
const SIZE: u64 = WORDS as u64 * 4;
pub(super) type Counters = [u32; WORDS];
pub(super) type Pair = [Option<Counters>; 2];

// shader_replace::open runs before adapter selection. Discovery only needs
// the request. Binding and execution require a live, compatible device.
pub(crate) fn configured() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_LIGHTING_STATS").as_deref() == Ok("1"))
}
pub(crate) fn requested() -> bool {
    (configured() && trace::enabled()) || guard::enabled()
}

pub(crate) fn supported(hash: &str) -> bool {
    matches!(
        hash,
        "34fb51b8a0312e82" | "940c2635dc1312f4" | "2dc364df5d3278b8" | "f22a76fcb967ee59"
    )
}

pub(super) fn buffer() -> Option<&'static ID3D12Resource> {
    use jaxe_shader::emit::{host_is_amd_vendor, view_heap_limit, view_title_limit};
    if !requested()
        || !host_is_amd_vendor()
        || view_heap_limit() != 999_999
        || view_title_limit() != SLOT - 3
    {
        return None;
    }
    static COUNTERS: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    let host = crate::host::host()?;
    COUNTERS
        .get_or_init(|| {
            if guard::enabled() {
                guard::zeros()?;
            }
            let b = host.uav_buffer(crate::hostmem::Pool::Diagnostics, SIZE)?;
            crate::host::name(&b, || "lighting branch counters".to_owned());
            Some(b)
        })
        .as_ref()
}
pub(crate) fn ready() -> bool {
    BOUND.load(std::sync::atomic::Ordering::Acquire) && buffer().is_some()
}

pub(crate) fn show(heap: &crate::descriptor::host::HostHeap, base: u32) {
    if base + 2 == SLOT
        && let Some(b) = buffer()
    {
        heap.raw_uav_at(SLOT, b, 0, SIZE);
        BOUND.store(true, std::sync::atomic::Ordering::Release);
        tracing::info!(slot = SLOT, "AMD lighting: private shader counters bound");
    }
}
pub(super) fn samples(hash: &str, id: u64) -> Option<[chain::Buffer; 2]> {
    if !supported(hash) || !crate::shader_replace::measured(hash) {
        return None;
    }
    let b = buffer()?;
    Some(["before", "after"].map(|edge| chain::Buffer {
        source: b.clone(),
        offset: 0,
        bytes: SIZE,
        stride: 4,
        key: if crate::shader_replace::measures_texture_reads(hash) {
            format!("probe_stats_{hash}_reads_dispatch{id}_{edge}")
        } else {
            format!("probe_stats_{hash}_dispatch{id}_{edge}")
        },
    }))
}
pub(super) fn decode(bytes: &[u8]) -> Option<Counters> {
    if bytes.len() != WORDS * 4 {
        return None;
    }
    Some(std::array::from_fn(|i| {
        u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
    }))
}

// Disjoint counters for different shaders allow nested work on another queue.
// An absent boundary is unknown. A zero delta requires both endpoints.
pub(super) fn record(row: &mut Frame, key: &str, data: Counters, frame: u64) {
    let Some((tag, edge)) = key.rsplit_once('_') else {
        return;
    };
    let pair = row.branch_stats.entry(tag.to_owned()).or_default();
    pair[usize::from(edge == "after")] = Some(data);
    let [Some(a), Some(b)] = *pair else { return };
    let hash = tag.split('_').nth(2).unwrap_or_default();
    guard::record(hash, &a, &b, frame);
    let (base, labels): (usize, &[&str]) = match hash {
        "34fb51b8a0312e82" => (
            0,
            &[
                "clear_even",
                "active",
                "bad_exposure",
                "disabled",
                "outside",
                "tested_taps",
                "invalid_depth_or_bounds",
                "occluded",
                "usable_taps",
                "no_weight",
                "bad_prev_exposure",
                "nonfinite_diffuse",
                "no_diffuse",
                "zero_cap",
                "blended",
                "spec_tested",
                "spec_wrong_sign",
                "spec_nonfinite",
                "spec_usable",
                "spec_no_weight",
                "half_zero_input",
                "half_zero_history",
                "half_blended",
                "half_cleared",
            ],
        ),
        "2dc364df5d3278b8" | "940c2635dc1312f4" => (
            if hash.starts_with("2dc") { 24 } else { 26 },
            &["clear_even", "no_probe_even"],
        ),
        "f22a76fcb967ee59" => (28, &["limit_1183", "limit_1492", "limit_1618"]),
        _ => return,
    };
    for (i, label) in labels.iter().enumerate() {
        let delta = b[base + i].wrapping_sub(a[base + i]);
        row.values
            .insert(format!("probe_stats_{hash}_{label}"), delta as f32);
    }
    if hash == "34fb51b8a0312e82" {
        for (i, key) in [
            "normal_off",
            "normal_low",
            "depth_low",
            "ao_low",
            "rough_ramp_low",
            "rough_scale_low",
            "material_low",
            "spec_scale_low",
            "short_history",
            "cap_one",
            "confidence_invalid",
            "static_candidate",
            "static_guarded",
            "parallax_high",
            "rough_enabled",
            "weight_valid",
        ]
        .iter()
        .enumerate()
        {
            row.values.insert(
                format!("probe_stats_{hash}_{key}"),
                b[32 + i].wrapping_sub(a[32 + i]) as f32,
            );
        }
    }
    if matches!(hash, "2dc364df5d3278b8" | "940c2635dc1312f4") {
        let start = if hash.starts_with("2dc") { 48 } else { 52 };
        for (i, label) in ["selected", "age_max", "age_invalid", "age_low"]
            .iter()
            .enumerate()
        {
            row.values.insert(
                format!("probe_stats_{hash}_{label}"),
                b[start + i].wrapping_sub(a[start + i]) as f32,
            );
        }
    }
    if tag.contains("_reads_") {
        let (base, labels): (usize, &[&str]) = match hash {
            "34fb51b8a0312e82" => (
                HISTORY,
                &[
                    "depth",
                    "tileMask",
                    "gbufNorm",
                    "gbufRough",
                    "gbufMat",
                    "curDiff",
                    "mv",
                    "prevDepth",
                    "prevNorm",
                    "prevMeta",
                    "prevDiff",
                    "halfDepthAo",
                    "giFlags",
                    "expLut",
                    "curSpec",
                    "prevSpec",
                    "curTrans",
                    "prevTrans",
                    "curHalf",
                    "prevHalf",
                ],
            ),
            "940c2635dc1312f4" | "2dc364df5d3278b8" => (
                guard::WORDS + usize::from(hash.starts_with("2dc")) * GATHER,
                &[
                    "atlas_lod0",
                    "atlas_lod1",
                    "atlas_lod2",
                    "atlas_lod3",
                    "sky_lod0",
                    "sky_lod1",
                    "sky_lod2",
                    "sky_lod3",
                    "sky_lod4",
                    "sky_lod5",
                    "sky_lod6",
                    "sky_lod7",
                    "height_a",
                    "height_b",
                    "depth_center",
                    "tile_mask",
                    "normal_roughness",
                    "material",
                    "bent_normal",
                    "flags",
                    "spec_normal",
                ],
            ),
            _ => (0, &[]),
        };
        let mut reads = BTreeMap::new();
        for (i, label) in labels.iter().enumerate() {
            let count = b[base + i].wrapping_sub(a[base + i]);
            reads.insert(*label, count);
            row.values
                .insert(format!("probe_stats_{hash}_{label}"), count as f32);
        }
        tracing::info!(frame, dispatch = tag, ?reads, "shader texture requests");
    }
    row.branch_stats.remove(tag);
}

pub(super) fn reuse(row: &Frame) -> Option<f32> {
    let active = *row.values.get("probe_stats_34fb51b8a0312e82_active")?;
    let blended = *row.values.get("probe_stats_34fb51b8a0312e82_blended")?;
    (active > 0. && blended <= active).then_some(blended / active)
}
pub(super) fn report_drops(h: &mut History, now: u64) {
    // Give delayed readbacks the same time as the picture monitor. Keep this
    // trigger independent of visible severity and never count it as a dark frame.
    let end = now.saturating_sub(18);
    if end <= h.inspected_through {
        return;
    }
    let start = (h.inspected_through + 1).max(end.saturating_sub(145));
    h.inspected_through = end;
    for frame in start..=end {
        let (Some(a), Some(b)) = (h.frames.get(&(frame - 1)), h.frames.get(&frame)) else {
            continue;
        };
        let (Some(previous), Some(current)) = (reuse(a), reuse(b)) else {
            continue;
        };
        if previous < 0.8 || current > 0.35 {
            continue;
        }
        let details: BTreeMap<_, _> = b
            .values
            .iter()
            .filter(|(k, _)| {
                k.starts_with("probe_stats_")
                    || k.ends_with("_age_nibble0")
                    || k.ends_with("_age_nibble1")
                    || k.ends_with("_age_nibble15")
                    || k.contains("_constants_in_")
                    || k.ends_with("_history_count1")
                    || k.ends_with("_exposure_in_scale")
            })
            .collect();
        tracing::info!(frame,previous,current,motion=?b.values.get("motion_px"),reset=b.reset,
            ui=?b.ui,fsr_before=?a.values.get("fsr_in"),fsr_now=?b.values.get("fsr_in"),?details,
            "AMD temporal GI: history reuse fell");
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counters_pair_per_dispatch_in_either_order_across_wrap() {
        let mut f = Frame::default();
        record(
            &mut f,
            "probe_stats_34fb51b8a0312e82_dispatch2_after",
            [1; WORDS],
            1,
        );
        record(
            &mut f,
            "probe_stats_34fb51b8a0312e82_dispatch1_before",
            [0; WORDS],
            1,
        );
        assert!(f.values.is_empty());
        record(
            &mut f,
            "probe_stats_34fb51b8a0312e82_dispatch2_before",
            [u32::MAX; WORDS],
            1,
        );
        assert_eq!(f.values["probe_stats_34fb51b8a0312e82_spec_usable"], 2.);
        assert_eq!(f.branch_stats.len(), 1);
        assert!(decode(&[0; 16]).is_none());
    }
}

#[test]
fn atlas_lod_counts_require_both_shader_samples() {
    let mut row = Frame::default();
    let mut counts = [0; WORDS];
    counts[guard::WORDS + 2] = 9;
    record(
        &mut row,
        "probe_stats_940c2635dc1312f4_reads_dispatch3_after",
        counts,
        3,
    );
    assert!(row.values.is_empty());
    counts[guard::WORDS + 2] = 2;
    record(
        &mut row,
        "probe_stats_940c2635dc1312f4_reads_dispatch3_before",
        counts,
        3,
    );
    assert_eq!(row.values["probe_stats_940c2635dc1312f4_atlas_lod2"], 7.0);
    assert_eq!(row.values["probe_stats_940c2635dc1312f4_atlas_lod1"], 0.0);
}

#[test]
fn only_matching_texture_variants_publish_disjoint_request_counts() {
    let mut row = Frame::default();
    let mut counts = [0; WORDS];
    counts[guard::WORDS + 7] = 8;
    counts[guard::WORDS + GATHER + 7] = 42;
    counts[HISTORY + 6] = 24;
    for tag in [
        "2dc364df5d3278b8_reads",
        "34fb51b8a0312e82_reads",
        "940c2635dc1312f4",
    ] {
        record(
            &mut row,
            &format!("probe_stats_{tag}_dispatch7_before"),
            [0; WORDS],
            4,
        );
        record(
            &mut row,
            &format!("probe_stats_{tag}_dispatch7_after"),
            counts,
            4,
        );
    }
    assert_eq!(row.values["probe_stats_2dc364df5d3278b8_sky_lod3"], 42.);
    assert_eq!(row.values["probe_stats_34fb51b8a0312e82_mv"], 24.);
    assert!(
        !row.values
            .contains_key("probe_stats_940c2635dc1312f4_sky_lod3")
    );
}
