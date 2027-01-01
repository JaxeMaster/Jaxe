//! Run in its own test binary: the switch and the host's traits are process-wide.
#![cfg(all(windows, feature = "host"))]
use jaxe_shader::emit::{self, validator::Validator};
use std::collections::HashMap;

const MESH: &str = "4e12d1e7c112dfc2";
const PIXEL: &str = "a5650efaef2741c6";
// The cable and the crop field meshes: nearby controls that keep the mesh stage.
const NATIVE: [&str; 2] = ["38ad582f523fd7cf", "b09233175cb86373"];

#[test]
#[ignore = "requires JAXE_MESH_COMPUTE=reported or unset, JAXE_TEST_SHADER_CACHE and the DXIL validator"]
fn reported_mesh_runs_as_compute_and_its_neighbours_keep_the_mesh_stage() {
    let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    let mut samples = HashMap::new();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        let id = blake3::hash(input).to_hex()[..16].to_owned();
        if id == MESH || id == PIXEL || NATIVE.contains(&id.as_str()) {
            samples.insert(id, input);
        }
    }
    emit::set_host_amd(true);
    emit::set_host_rdna(true);
    emit::set_host_rdna2(false);
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);

    // Another adapter is never selected, whatever the switch says.
    emit::set_host_rdna3(0x73bf, "AMD Radeon RX 6900 XT");
    assert!(!emit::mesh_compute_enabled());
    assert!(emit::translate(samples[MESH]).unwrap().mesh_emu.is_none());
    let plain: HashMap<_, _> = samples.iter().map(|(id, c)| (id.clone(), emit::rules_for(c))).collect();

    emit::set_host_rdna3(0x744c, "AMD Radeon RX 7900 XT");
    let flag = std::env::var("JAXE_MESH_COMPUTE").unwrap_or_default();
    let asked = match std::env::var("JAXE_RDNA3_WAXMAN").as_deref() {
        Ok("auto") => flag != "0",
        Err(_) | Ok("") => flag.trim().is_empty() || flag.trim().eq_ignore_ascii_case("reported"),
        _ => false,
    };
    assert_eq!(emit::mesh_compute_enabled(), asked);
    let mesh = emit::translate(samples[MESH]).unwrap();
    assert_eq!(mesh.mesh_emu.is_some(), asked);
    assert_eq!(emit::rules_for(samples[MESH]) != plain[MESH], asked);

    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    let pixel = emit::translate(samples[PIXEL]).unwrap();
    let mut parts = vec![("pixel", pixel.dxil.clone())];
    if let Some(info) = &mesh.mesh_emu {
        assert_eq!((info.max_vertices, info.max_primitives), (128, 128));
        assert!(info.reads_group_id);
        eprintln!("bytes a group {}", info.group_bytes());
        parts.push(("unpack", emit::unpack_vertex_shader(info, Some(&pixel.dxil)).unwrap()));
    }
    parts.push(("mesh", mesh.dxil));
    for id in NATIVE {
        assert_eq!(emit::rules_for(samples[id]), plain[id], "{id}");
        let native = emit::translate(samples[id]).unwrap();
        assert!(native.mesh_emu.is_none(), "{id}");
        parts.push((id, native.dxil));
    }
    for (name, mut bytes) in parts {
        validator.validate(&mut bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}
