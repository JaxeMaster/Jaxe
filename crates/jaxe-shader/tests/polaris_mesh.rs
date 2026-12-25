//! Run in its own test binary. Device capabilities are process-wide.
#![cfg(all(windows, feature = "host"))]
use jaxe_shader::emit::{self, validator::Validator};
use std::collections::HashMap;

#[test]
#[ignore = "requires JAXE_TEST_SHADER_CACHE and the DXIL validator"]
fn polaris_mesh_compute_and_unpack_validate() {
    let pairs = [
        ("59874b28fd64363d", "43e24028d4a1faef"),
        ("72da0ba1efaec1e0", "f337b57e3bff37d6"),
        ("2475023fb5517763", "fbea37db116d7554"),
        ("df0816d7d5f1f1a2", "566d495fd1b1fbd6"),
        ("7984977f257b22a1", "f02a614d42acda00"),
        ("ba7d59cbdc728d60", "9a983320ff30370d"),
        ("5fd6ab0653f0f0b7", "2961e769455ec832"),
    ];
    let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    let rays = ["b58eb3ca6ee46427","0873f80dd84a3c5c"];
    let mut samples = HashMap::new();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        let key = blake3::hash(input).to_hex();
        let id = &key[..16];
        if rays.contains(&id) || pairs.iter().any(|&(ms, ps)| id == ms || id == ps) {
            samples.insert(id.to_owned(), input);
        }
    }

    emit::set_host_amd(true);
    emit::set_host_rdna(false);
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(false);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    emit::set_polaris();
    for id in rays {
        let mut shader = emit::translate(samples[id]).unwrap();
        assert!(!shader.root_srvs.iter().any(|&s| emit::sites::is_rtas_slot(s)));
        validator.validate(&mut shader.dxil).unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    for (mesh, pixel) in pairs {
        let cs = emit::translate(samples[mesh]).unwrap();
        let ps = emit::translate(samples[pixel]).unwrap();
        let info = cs.mesh_emu.as_ref().expect("missing emulation metadata");
        if mesh == "59874b28fd64363d" {
            assert_eq!((info.max_vertices, info.max_primitives), (128, 128));
        }
        let vs = emit::unpack_vertex_shader(info, Some(&ps.dxil)).unwrap();
        for (stage, mut bytes) in [("cs", cs.dxil), ("vs", vs), ("ps", ps.dxil)] {
            validator
                .validate(&mut bytes)
                .unwrap_or_else(|e| panic!("{mesh} / {pixel} {stage}: {e}"));
        }
    }
}
