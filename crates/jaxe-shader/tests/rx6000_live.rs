//! Offline check with a local created-shaders.bin. No game data is shipped.
#![cfg(all(windows, feature = "host"))]

use jaxe_shader::emit::{
    self,
    host::{Host, stub_vs},
    validator::Validator,
};
use std::{collections::HashMap, fs, process::Command};

const CARPET: (&str, &str) = ("4e12d1e7c112dfc2", "a5650efaef2741c6");
const ALPHA: [&str; 9] = [
    "f1406e86aae17e7e",
    "0fbc5c91bdab02d2",
    "59b1ba494f18c894",
    "b37565055f2f7d3b",
    "c5d4ff74b695d1f2",
    "35dff73759428365",
    "43fc2af1f70920f1",
    "c10e7d95d8266d2a",
    "b8ca32a6899b87fb",
];
const FALLBACK: [&str; 3] = ["4bb6ceeea27c569d", "617abdf6d571589a", "cf6a7269ef722b15"];
const EDGES: [(&str, &str); 2] = [
    ("45f081396c2c59ba", "59b1ba494f18c894"),
    ("63083c777948927a", "b8ca32a6899b87fb"),
];
const LOADING: [(&str, &str); 3] = [
    ("b33a788ba3adc9bf", "7b5e713a559fc728"),
    ("c6181160bd6502cd", "2cbe6dcb808ceb68"),
    ("c6a7e6643a363179", "467477a19ec4864e"),
];
const COMPUTE: [&str; 4] = [
    "3e28ebd6128bd351",
    "3e7c51f5a390d0f0",
    "0a5ecfee6b79e13b",
    "5cf00dc39042edaf",
];

fn dump(dxil: &[u8]) -> String {
    let path = std::env::temp_dir().join(format!("jaxe-live-{}.dxil", std::process::id()));
    fs::write(&path, dxil).unwrap();
    let result = Command::new("dxc").arg("-dumpbin").arg(&path).output();
    fs::remove_file(path).unwrap();
    let result = result.unwrap();
    assert!(result.status.success());
    String::from_utf8(result.stdout).unwrap()
}

#[test]
#[ignore = "requires JAXE_TEST_SHADER_CACHE, DXC, DXIL validator and a D3D12 device"]
fn rx6000_live_views_reach_the_driver() {
    let cache = fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = cache.strip_prefix(b"VICPSHD1").unwrap();
    let mut samples = HashMap::new();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        let hash = blake3::hash(input).to_hex();
        let id = &hash[..16];
        if ALPHA.contains(&id)
            || id == CARPET.0
            || id == CARPET.1
            || EDGES.iter().any(|&(mesh, _)| id == mesh)
            || id == "16400b2f082a2006"
            || FALLBACK.contains(&id)
            || COMPUTE.contains(&id)
            || id == "012a82c089afd62f"
            || LOADING.iter().any(|&(vs, ps)| vs == id || ps == id)
        {
            samples.insert(id.to_owned(), input);
        }
    }
    emit::set_host_amd(true);
    emit::set_host_rdna(true);
    emit::set_host_rdna2(true);
    emit::set_host_rx6000(true);
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    let host = Host::new().unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    let mut checked = |id: &str, masked: bool| {
        let shader = if masked {
            emit::translate_quad_masked(samples[id])
        } else {
            emit::translate(samples[id])
        }
        .unwrap();
        validator.validate(&mut shader.dxil.clone()).unwrap();
        shader
    };
    // A forced profile on another adapter must not activate the RX 6000 path.
    emit::set_host_rx6000(false);
    assert!(!emit::guard_pixel_lanes());
    let control = checked("012a82c089afd62f", false);
    let prior = checked(ALPHA[0], false);
    let keys = EDGES.map(|(_, ps)| emit::rules_for(samples[ps]));
    let carpet_key = emit::rules_for(samples[CARPET.1]);
    let windows = emit::rules_for(samples["b37565055f2f7d3b"]);
    let plain_key = emit::rules_for(samples["012a82c089afd62f"]);
    let base_mask = emit::shader_opt();
    emit::set_host_rx6000(true);
    assert!(emit::guard_pixel_lanes());
    assert_ne!(prior.dxil, checked(ALPHA[0], false).dxil);
    let edges = std::env::var("JAXE_RX6000_QUAD_EDGES").is_ok_and(|s| s.trim() == "1");
    let glass = std::env::var("JAXE_RX6000_GLASS_OPT").unwrap_or_default();
    for (hash, word) in [
        (0xb375_6505_5f2f_7d3b, "windows"),
        (0xc5d4_ff74_b695_d1f2, "vehicle"),
    ] {
        let enabled = (glass.trim() == word || glass.trim() == "both")
            && base_mask == 196_863
            && !emit::heap_nonuniform_programs().contains(&hash);
        assert_eq!(emit::rx6000_glass_passes(hash).is_some(), enabled);
    }
    assert_eq!(
        windows != emit::rules_for(samples["b37565055f2f7d3b"]),
        emit::rx6000_glass_passes(0xb375_6505_5f2f_7d3b).is_some()
    );
    assert_eq!(plain_key, emit::rules_for(samples["012a82c089afd62f"]));
    assert_ne!(carpet_key, emit::rules_for(samples[CARPET.1]));
    let carpet_mesh = checked(CARPET.0, false);
    for masked in [false, true] {
        let pixel = checked(CARPET.1, masked);
        assert!(emit::live_quads_fell_back().is_none());
        assert_eq!(emit::live_quads_lowered(), [0, 2]);
        let asm = dump(&pixel.dxil);
        assert!(asm.contains("call i32 @dx.op.waveReadLaneAt.i32"));
        assert!(asm.contains("call void @dx.op.discard(i32 82, i1 true)"));
        host.mesh_pipeline(&carpet_mesh, &pixel).unwrap();
    }
    for ((mesh, ps), key) in EDGES.into_iter().zip(keys) {
        let mesh = checked(mesh, false);
        for masked in [false, true] {
            let pixel = checked(ps, masked);
            assert!(emit::live_quads_fell_back().is_none(), "{ps}");
            assert_eq!(
                emit::live_quads_lowered(),
                if edges { [2, 0] } else { [0, 1] },
                "{ps} masked={masked}"
            );
            assert_eq!(key != emit::rules_for(samples[ps]), edges, "{ps}");
            let asm = dump(&pixel.dxil);
            assert_eq!(
                asm.matches("call i32 @dx.op.waveReadLaneFirst").count(),
                1,
                "{ps}"
            );
            let sample = "call %dx.types.ResRet.f32 @dx.op.sample.";
            let bias = "call %dx.types.ResRet.f32 @dx.op.sampleBias.";
            assert_eq!(asm.matches(sample).count(), 9, "{ps}");
            assert_eq!(asm.matches(bias).count(), 3, "{ps}");
            assert_eq!(
                asm.matches("call void @dx.op.storeOutput").count(),
                11,
                "{ps}"
            );
            assert!(asm.contains("call i32 @dx.op.waveReadLaneAt"));
            // The old form has six unrelated quad reads late in the shader.
            // Check the actual cut between bias samples and the next texture.
            let before_sample = asm.split_once(sample).unwrap().0;
            let cut = before_sample.rsplit_once(bias).unwrap().1;
            assert_eq!(
                cut.matches("call i32 @dx.op.quadReadLaneAt").count(),
                if edges { 4 } else { 0 }
            );
            assert_eq!(cut.contains("call void @dx.op.discard"), edges, "{ps}");
            host.mesh_pipeline(&mesh, &pixel).unwrap();
        }
    }
    let mut translate = |id: &str| checked(id, false);
    let small = translate("16400b2f082a2006");
    assert_eq!(
        emit::live_quads_lowered(),
        if edges { [2, 0] } else { [0, 1] }
    );
    host.pipeline(&stub_vs(&small).unwrap(), &small).unwrap();
    for ps in FALLBACK {
        let shader = translate(ps);
        assert!(emit::live_quads_fell_back().is_some(), "{ps}");
        host.pipeline(&stub_vs(&shader).unwrap(), &shader).unwrap();
    }
    for ps in ALPHA {
        let shader = translate(ps);
        assert_eq!(emit::shader_opt(), base_mask, "{ps}");
        assert!(emit::live_quads_fell_back().is_none(), "{ps}");
        let asm = dump(&shader.dxil);
        assert!(asm.contains("call i32 @dx.op.waveReadLaneAt.i32"), "{ps}");
        assert!(asm.contains("call i1 @dx.op.isHelperLane"), "{ps}");
        assert!(asm.contains("call void @dx.op.discard"), "{ps}");
        if ALPHA[..2].contains(&ps) {
            let (before, after) = asm.split_once("call void @dx.op.discard").unwrap();
            assert_eq!(
                before.matches("call i32 @dx.op.quadReadLaneAt").count(),
                4,
                "{ps}"
            );
            let (mask, _) = after.split_once("call i32 @dx.op.waveReadLaneAt").unwrap();
            assert!(mask.contains("call i1 @dx.op.isHelperLane"), "{ps}");
            assert!(mask.contains("@dx.op.waveActiveBallot"), "{ps}");
        }
        host.pipeline(&stub_vs(&shader).unwrap(), &shader).unwrap();
    }
    for (vs, ps) in LOADING {
        let shader = translate(ps);
        let asm = dump(&shader.dxil);
        assert!(
            !asm.contains("dx.op.isHelperLane") && !asm.contains("dx.op.discard"),
            "{ps}"
        );
        assert!(asm.contains("call i32 @dx.op.waveReadLaneAt.i32"), "{ps}");
        host.pipeline(&translate(vs), &shader).unwrap();
    }
    let plain = translate("012a82c089afd62f");
    assert_eq!(plain.dxil, control.dxil);
    let asm = dump(&plain.dxil);
    assert!(!asm.contains("dx.op.isHelperLane") && !asm.contains("dx.op.discard"));
    host.pipeline(&stub_vs(&plain).unwrap(), &plain).unwrap();
    for cs in COMPUTE {
        let shader = translate(cs);
        let asm = dump(&shader.dxil);
        assert!(
            !asm.contains("dx.op.isHelperLane") && !asm.contains("dx.op.discard"),
            "{cs}"
        );
        let mut dynamic = 0;
        for line in asm
            .lines()
            .filter(|l| l.contains("@dx.op.createHandleFromHeap(i32 218, i32 %"))
        {
            assert!(line.contains("i1 true)"), "{cs}: {line}");
            dynamic += 1;
        }
        assert!(dynamic > 0);
        host.compute_pipeline(&shader).unwrap();
    }
}

#[test]
#[ignore = "isolated RX 6000 profile with JAXE_TEST_SHADER_CACHE and D3D12"]
fn tuned_compute_changes_lighting_but_preserves_guarded_programs() {
    let cache = fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = cache.strip_prefix(b"VICPSHD1").unwrap();
    let lighting = ["776d835da5ffa646", "87df99711607dd60", "8a7b68076089f7a8", "39f0e9aeb156a61c"];
    let mut samples = HashMap::new();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        let hash = blake3::hash(input).to_hex();
        let id = &hash[..16];
        if lighting.contains(&id) || COMPUTE.contains(&id) || id == ALPHA[0] {
            samples.insert(id.to_owned(), input);
        }
    }
    emit::set_host_amd(true);
    emit::set_host_rdna(true);
    emit::set_host_rdna2(true);
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    emit::set_rx6000_gather_opt(true);
    emit::set_rx6000_compute(true);
    emit::set_host_rx6000(false);
    assert!(emit::uniform_loads());
    emit::set_host_rx6000(true);
    assert!(emit::guard_pixel_lanes() && !emit::uniform_loads());
    let host = Host::new().unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    let mut changed = 0;
    for id in lighting.into_iter().chain(COMPUTE).chain([ALPHA[0]]) {
        let input = samples[id];
        emit::set_rx6000_compute(false);
        let mut baseline = emit::translate(input).unwrap();
        emit::set_rx6000_compute(true);
        let mut tuned = emit::translate(input).unwrap();
        validator.validate(&mut tuned.dxil.clone()).unwrap();
        if id != ALPHA[0] {
            host.compute_pipeline(&tuned).unwrap();
        }
        let differs = std::mem::take(&mut baseline.dxil) != std::mem::take(&mut tuned.dxil);
        assert_eq!(format!("{baseline:?}"), format!("{tuned:?}"), "{id}");
        if lighting.contains(&id) {
            changed += usize::from(differs);
        } else {
            assert!(!differs, "{id}");
        }
    }
    eprintln!("{changed} lighting programs changed");
    assert!(changed > 0);
}
