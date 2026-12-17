//! Opt-in regression using the user's own created-shaders.bin. This creates
//! pipelines on the default D3D12 adapter without launching the game.
#![cfg(all(windows, feature = "host"))]

use jaxe_shader::emit::{self, host::Host};
use std::collections::HashMap;

const MESH: &str = "45f081396c2c59ba";
const PIXEL: &str = "59b1ba494f18c894";
const FIRE_MESH: &str = "63083c777948927a";
const FIRE_PIXEL: &str = "b8ca32a6899b87fb";
const CULL: &str = "3b471c122be79b3e";

fn shaders(cache: &[u8]) -> HashMap<String, &[u8]> {
    let mut found = HashMap::new();
    let mut bytes = &cache[8..];
    while let Some((size, rest)) = bytes.split_first_chunk::<4>() {
        let n = u32::from_le_bytes(*size) as usize;
        let (shader, remaining) = rest.split_at(n);
        bytes = remaining;
        let hash = blake3::hash(shader).to_hex();
        let id = &hash.as_str()[..16];
        if matches!(id, MESH | PIXEL | CULL | FIRE_MESH | FIRE_PIXEL) {
            found.insert(id.to_owned(), shader);
            if found.len() == 5 {
                break;
            }
        }
    }
    found
}

#[test]
#[ignore = "requires JAXE_MESH_TEST_CACHE, exact counts, DXC, DXV and D3D12 mesh hardware"]
fn teleport_mesh_bounds() {
    assert_eq!(std::env::var("JAXE_MESH_COUNTS").as_deref(), Ok("exact"));
    let file = std::env::var_os("JAXE_MESH_TEST_CACHE").unwrap();
    let cache = std::fs::read(file).unwrap();
    let inputs = shaders(&cache);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    emit::set_host_amd(true);
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    emit::set_host_rdna(true);
    emit::set_host_rdna2(true);

    let cull = emit::translate(inputs[CULL]).unwrap();
    let asm = |dxil: &[u8]| {
        let path = std::env::temp_dir().join(format!("jaxe-mesh-{}.dxil", std::process::id()));
        std::fs::write(&path, dxil).unwrap();
        let valid = std::process::Command::new("dxv")
            .arg(&path)
            .output()
            .unwrap();
        let dump = std::process::Command::new("dxc")
            .arg("-dumpbin")
            .arg(&path)
            .output()
            .unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(valid.status.success(), "{valid:?}");
        assert!(dump.status.success(), "{dump:?}");
        String::from_utf8(dump.stdout).unwrap()
    };
    asm(&cull.dxil);
    let host = Host::new().unwrap();
    host.compute_pipeline(&cull).unwrap();
    for (m, p, offset) in [(MESH, PIXEL, 3), (FIRE_MESH, FIRE_PIXEL, 4)] {
        let mesh = emit::translate(inputs[m]).unwrap();
        let pixel = emit::translate(inputs[p]).unwrap();
        let probe = emit::translate_mesh_probe(inputs[m], emit::heap_view_slot() + offset).unwrap();
        assert_eq!(emit::translate(inputs[m]).unwrap().dxil, mesh.dxil);
        assert!(emit::amd_immediate_discard(
            u64::from_str_radix(p, 16).unwrap()
        ));
        for (shader, instrumented) in [(&mesh, false), (&probe, true)] {
            let ir = asm(&shader.dxil);
            let (before, after) = ir
                .split_once("call void @dx.op.setMeshOutputCounts(")
                .unwrap();
            assert!(before.contains("call void @dx.op.barrier("));
            assert!(
                !before.contains("ret void"),
                "{m} can exit before setting counts"
            );
            if m == FIRE_MESH {
                let limits = |number: &str| {
                    before
                        .lines()
                        .filter(|line| line.contains("icmp uge i32") && line.ends_with(number))
                        .count()
                };
                assert_eq!(limits(", 4096"), 1);
                assert_eq!(limits(", 256"), 4);
                assert_eq!(before.contains("@dx.op.atomicBinOp.i32"), instrumented);
                if instrumented {
                    assert!(
                        before
                            .lines()
                            .any(|line| line.contains("@dx.op.atomicBinOp.i32")
                                && line.contains("i32 0, i32 12,"))
                    );
                }
            }
            let args = after.split_once(')').unwrap().0;
            let counts: Vec<_> = args.split(", i32 ").skip(1).collect();
            assert_eq!(counts.len(), 2);
            for n in &counts {
                assert!(n.starts_with('%'));
                assert!(
                    after
                        .lines()
                        .any(|line| line.contains("icmp ult i32") && line.ends_with(n))
                );
            }
            let vertex = counts[0];
            let refs = after
                .lines()
                .filter(|line| line.contains("icmp uge i32") && line.ends_with(vertex));
            assert!(refs.count() >= 3);
            assert!(after.contains("@dx.op.storeVertexOutput"));
            assert!(after.contains("@dx.op.emitIndices"));
            assert_eq!(after.contains("@dx.op.atomicBinOp.i32"), instrumented);
        }
        let pixel_ir = asm(&pixel.dxil);
        assert_eq!(pixel_ir.matches("call void @dx.op.discard(").count(), 1);
        let mad = "call half @dx.op.tertiary.f16(i32 46,";
        let required = emit::OPT_F16_MAD | emit::OPT_F16_OPS | emit::OPT_NATIVE_F16;
        assert_eq!(
            pixel_ir.contains(mad),
            emit::shader_opt() & required == required,
            "unexpected native half multiply-add selection in {p}"
        );
        host.mesh_pipeline(&mesh, &pixel).unwrap();
        host.mesh_pipeline(&probe, &pixel).unwrap();
    }
}
