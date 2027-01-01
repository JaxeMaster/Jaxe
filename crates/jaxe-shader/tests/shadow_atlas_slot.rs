//! The standard replacement pack has four Wave32 tracers and a separate
//! two-wave Full pass. A single shared entry can race or leak between tiles.
use std::path::Path;

#[test]
fn multi_tile_tracers_reduce_visibility_class_and_moments_without_shared_scratch() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let mut failures = Vec::new();
    for (hash, tile, count, visibility, class, square, sum) in [
        (
            "0e64f14fae060d04",
            "_261",
            2,
            "_19262",
            "_19264",
            "_19240",
            "_19265",
        ),
        (
            "96ccb14ef981fd85",
            "_237",
            4,
            "_22317",
            "_22319",
            "_22295",
            "_22320",
        ),
    ] {
        let src = std::fs::read_to_string(dir.join(format!("{hash}.compute.hlsl"))).unwrap();
        if src.contains("groupshared")
            || !src.contains(&format!("shadow_tile_reduce({tile}, {count}u,"))
            || !src.contains(&format!("{visibility} = stats.low.x == stats.high.x;"))
            || !src.contains(&format!("{class} = stats.low.y == stats.high.y;"))
            || !src.contains(&format!("{square} = stats.moments.x;"))
            || !src.contains(&format!("{sum} = float(stats.moments.y);"))
        {
            failures.push(hash);
        }
    }
    assert!(
        failures.is_empty(),
        "unsafe shadow tile statistics: {failures:?}"
    );
}

#[test]
fn single_wave_tracers_consume_only_their_own_atlas_slot() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let mut failures = Vec::new();
    for (hash, tile, count, previous, slot) in [
        ("002e93a6cc2aa355", "0u", 1, "_79[512u]", "_17861"),
        ("dbdbf36298727135", "0u", 1, "_77[512u]", "_33649"),
        ("0e64f14fae060d04", "_261", 2, "_91[_19578]", "_19544"),
        ("96ccb14ef981fd85", "_237", 4, "_92[_22651]", "_22614"),
    ] {
        let source = std::fs::read_to_string(dir.join(format!("{hash}.compute.hlsl"))).unwrap();
        let assignment = format!("publishedSlot = {slot};");
        let consume =
            format!("uint atlasSlot = shadow_atlas_slot(publishedSlot, {tile}, {count}u);");
        let linked = source
            .split_once("uint publishedSlot = 0u;")
            .and_then(|(_, s)| s.split_once(&assignment))
            .and_then(|(_, s)| s.split_once(&consume))
            .is_some_and(|(_, tail)| {
                tail.contains("4294967040u + atlasSlot") && tail.contains("255u < atlasSlot")
            });
        if !linked
            || source.contains(previous)
            || !source.contains("[numthreads(32, 1, 1)]")
            || !source.contains("[WaveSize(32)]")
        {
            failures.push(hash);
        }
    }
    let full = std::fs::read_to_string(dir.join("07c93bfb77fecebb.compute.hlsl")).unwrap();
    let (_, after_write) = full.split_once("_79[1024u] =").unwrap();
    let (handoff, _) = after_write.split_once(" + _79[1024u]").unwrap();
    assert!(handoff.contains("GroupMemoryBarrierWithGroupSync()"));
    assert!(
        failures.is_empty(),
        "unsynchronized atlas slots: {failures:?}"
    );
}
