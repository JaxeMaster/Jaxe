//! Opt-in check for #149 using a local created-shaders.bin. This exercises the
//! real translation path with the RDNA 2 profile on any SM 6.6 D3D12 device.
#![cfg(all(windows, feature = "host"))]

use jaxe_shader::emit::{self, host::Host, validator::Validator};
use std::{fs, process::Command};

#[test]
#[ignore = "requires JAXE_TEST_SHADER_CACHE, DXC, DXIL validator and D3D12"]
fn rdna2_dynamic_heap_handles_stay_nonuniform() {
    let cache = fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = cache
        .strip_prefix(b"VICPSHD1")
        .expect("created-shaders.bin");
    let mut wanted = vec!["3e28ebd6128bd351", "3e7c51f5a390d0f0"];
    emit::set_host_amd(true);
    emit::set_host_rdna(true);
    emit::set_host_rdna2(true);
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);

    let host = Host::new().unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let Some((input, tail)) = rest.split_at_checked(u32::from_le_bytes(*size) as usize) else {
            break;
        };
        records = tail;
        let hash = blake3::hash(input).to_hex();
        let id = &hash.as_str()[..16];
        if !wanted.contains(&id) {
            continue;
        }
        let shader = emit::translate(input).unwrap();
        validator.validate(&mut shader.dxil.clone()).unwrap();
        host.compute_pipeline(&shader).unwrap();

        let path = std::env::temp_dir().join(format!("jaxe-{id}-{}.dxil", std::process::id()));
        fs::write(&path, &shader.dxil).unwrap();
        let dump = Command::new("dxc").arg("-dumpbin").arg(&path).output();
        fs::remove_file(path).unwrap();
        let dump = dump.unwrap();
        assert!(dump.status.success(), "{dump:?}");
        let asm = String::from_utf8(dump.stdout).unwrap();
        let mut dynamic = 0;
        for line in asm.lines() {
            if line.contains("@dx.op.createHandleFromHeap(i32 218, i32 %") {
                assert!(
                    line.contains("i1 true)"),
                    "{id} lost nonUniformIndex on {line}"
                );
                dynamic += 1;
            }
        }
        assert!(dynamic > 0, "no dynamic heap handles in {id}");
        wanted.retain(|&h| h != id);
        if wanted.is_empty() {
            return;
        }
    }
    panic!("missing shaders in cache {wanted:?}");
}
