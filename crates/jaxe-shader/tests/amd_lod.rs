//! Check real mesh/pixel pairs from a private created-shaders.bin.
#![cfg(all(windows, feature = "host"))]

use jaxe_shader::emit::{self, host::Host, validator::Validator};
use std::{collections::HashMap, fs, process::Command};

const PAIRS: [(&str, &str); 16] = [
    ("9bfc2a16c35cb95b", "6590393ed93ff071"),
    ("7f7b42a21c8e68e3", "b5640b1075483a54"),
    ("38ad582f523fd7cf", "d42a2d8a9d2c954a"),
    ("8f690b0f5dbbce02", "271a87c54ac648a5"),
    ("4e12d1e7c112dfc2", "a5650efaef2741c6"),
    ("3ce15f2bd17b699c", "ef111e39488b7561"),
    ("82585ef9bcdc4f9f", "794198ca2f7c9b67"),
    ("41746154e1045330", "1b76a3859a228436"),
    ("bad29c92addfa881", "26319e68357cef57"),
    ("3a087a87f2a2ad3c", "89069e131eabee03"),
    ("9dba67126e051d99", "35625827a266650a"),
    ("99c292b3de384d5e", "d5bd4e47430e3b15"),
    ("f9fd1dbc92f328cf", "04c03f1fbca6e95a"),
    ("9e3584abcc819e6c", "b8df138593588098"),
    // Same mesh as the dive, but a material that needs alpha clipping.
    ("9bfc2a16c35cb95b", "8a5351822b1a4929"),
    // The dive shader's twin, taken by `wide` alone.
    ("db4835a364449a45", "09eb0a73df63b87d"),
];

fn disassemble(dxil: &[u8]) -> String {
    let path = std::env::temp_dir().join(format!("jaxe-lod-{}.dxil", std::process::id()));
    fs::write(&path, dxil).unwrap();
    let dump = Command::new("dxc").arg("-dumpbin").arg(&path).output();
    fs::remove_file(path).unwrap();
    let dump = dump.unwrap();
    assert!(dump.status.success(), "{dump:?}");
    String::from_utf8(dump.stdout).unwrap()
}

#[test]
#[ignore = "requires JAXE_TEST_SHADER_CACHE, DXC, DXIL validator and a D3D12 mesh shader device"]
fn lod_fix_keeps_mesh_draws_alpha_clipping_and_quad_masks() {
    // Switches are read once per process.
    if std::env::var_os("JAXE_TEST_LOD_CHILD").is_none() {
        // RX 7000 with native half arithmetic, and the capability fallback.
        for (mask, mode) in [
            ("33493247", ""),
            ("33493247", "rdna3"),
            ("33493247", "all"),
            ("33493247", "wide"),
            ("16716031", ""),
            ("16716031", "rdna3"),
            ("16716031", "all"),
            ("16716031", "wide"),
            ("33493247", "0"),
            ("33493247", "1"),
            ("16716031", "0"),
            ("16716031", "1"),
        ] {
            let mut child = Command::new(std::env::current_exe().unwrap());
            if mode.is_empty() {
                child.env_remove("JAXE_AMD_LOD_FIX");
            } else {
                child.env("JAXE_AMD_LOD_FIX", mode);
            }
            let result = child
                .args([
                    "--ignored",
                    "--exact",
                    "lod_fix_keeps_mesh_draws_alpha_clipping_and_quad_masks",
                ])
                // This fixture builds native mesh PSOs. Exercise the default
                // compute path separately in the mesh_compute fixture.
                .env("JAXE_RDNA3_WAXMAN", "0")
                .env("JAXE_TEST_LOD_CHILD", "1")
                .env("JAXE_SHADER_OPT", mask)
                .output()
                .unwrap();
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed;"),
                "mask {mask}, mode {mode}: {result:?}"
            );
        }
        return;
    }

    let data = fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    let mut samples = HashMap::new();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        let hash = blake3::hash(input).to_hex();
        let id = &hash[..16];
        if PAIRS.iter().any(|&(ms, ps)| id == ms || id == ps) {
            samples.insert(id.to_owned(), input);
        }
    }

    emit::set_host_amd(true);
    emit::set_host_rdna(true);
    emit::set_host_rdna3(0x744c, "AMD Radeon RX 7900 XT");
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    let host = Host::new().unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    let mode = std::env::var("JAXE_AMD_LOD_FIX").unwrap_or_default();
    let trial = matches!(mode.as_str(), "" | "rdna3" | "all" | "wide");
    assert_eq!(emit::rdna3_lod_trial(), trial);
    // One remaining kill alone could also mean the alpha test was lost.
    // Check both positions in the native program that feeds translation.
    let carpet = jaxe_shader::Container::parse(samples["a5650efaef2741c6"]).unwrap();
    let part = carpet.part(jaxe_shader::FourCC::DXIL).unwrap();
    let native = jaxe_shader::native_programs(part.data).unwrap();
    let code = &native[0].code;
    let patched = native[0].patched_code();
    assert_eq!(patched[0x188..0x19c], code[0x188..0x19c]);
    assert_eq!(patched[0x480..0x494] != code[0x480..0x494], trial);

    for (mesh, pixel) in PAIRS {
        let ms = emit::translate(samples[mesh]).unwrap();
        let fixed = match mode.as_str() {
            "1" => matches!(
                pixel,
                "6590393ed93ff071" | "b5640b1075483a54" | "d42a2d8a9d2c954a"
            ),
            "" | "rdna3" => matches!(
                pixel,
                "6590393ed93ff071" | "b5640b1075483a54" | "271a87c54ac648a5" | "a5650efaef2741c6"
            ),
            "all" => !matches!(
                pixel,
                "d42a2d8a9d2c954a" | "8a5351822b1a4929" | "09eb0a73df63b87d"
            ),
            "wide" => pixel != "d42a2d8a9d2c954a",
            _ => false,
        };
        assert_eq!(
            emit::amd_lod_fix(u64::from_str_radix(pixel, 16).unwrap()),
            fixed,
            "{pixel}"
        );
        assert_eq!(emit::rules_for(samples[pixel]) != [0; 32], fixed, "{pixel}");
        for quad in [false, true] {
            let ps = if quad {
                emit::translate_quad_masked(samples[pixel])
            } else {
                emit::translate(samples[pixel])
            }
            .unwrap();
            validator.validate(&mut ps.dxil.clone()).unwrap();
            host.mesh_pipeline(&ms, &ps).unwrap();
            let asm = disassemble(&ps.dxil);
            let kills = asm.matches("call void @dx.op.discard").count();
            if pixel == "a5650efaef2741c6" {
                if fixed && !quad {
                    let variant = emit::translate_waxman(samples[pixel], emit::Waxman::Depth).unwrap();
                    validator.validate(&mut variant.dxil.clone()).unwrap();
                    host.mesh_pipeline(&ms, &variant).unwrap();
                    let depth = disassemble(&variant.dxil);
                    assert!(depth.contains("SV_Depth"), "missing cutout depth");
                    assert!(!depth.contains("call void @dx.op.discard"));
                    // Trace the exported depth back to the position Z input and zero.
                    let pos = depth.lines().find(|line| line.contains(
                        "call float @dx.op.loadInput.f32(i32 4, i32 0, i32 0, i8 2,"
                    )).unwrap().split_whitespace().next().unwrap();
                    let store = depth.lines().find(|line| line.contains(
                        "call void @dx.op.storeOutput.f32(i32 5, i32 6, i32 0, i8 0, float "
                    )).unwrap();
                    let value = store.split("float ").nth(1).unwrap().split(')').next().unwrap();
                    let select = depth.lines().find(|line|
                        line.trim_start().starts_with(&format!("{value} = select i1 "))
                    ).unwrap();
                    assert!(select.contains(&format!("float {pos},")) || select.ends_with(&format!("float {pos}")));
                    assert!(select.contains("float 0.000000e+00"));
                    let cs = emit::translate_waxman(samples[mesh], emit::Waxman::Compute).unwrap();
                    assert!(cs.mesh_emu.is_some());
                    validator.validate(&mut cs.dxil.clone()).unwrap();
                    assert!(emit::translate_waxman(samples[pixel], emit::Waxman::Compute).is_err());
                    assert!(emit::translate_waxman(samples[mesh], emit::Waxman::Depth).is_err());
                    assert_eq!(emit::translate(samples[mesh]).unwrap().dxil, ms.dxil);
                    assert_eq!(emit::translate(samples[pixel]).unwrap().dxil, ps.dxil);
                }
                assert!(kills > usize::from(quad), "lost alpha cutout");
                assert_eq!(
                    emit::live_quad_kills(samples[pixel]),
                    if fixed { 1 } else { 2 }
                );
            } else if pixel == "8a5351822b1a4929" {
                // `wide` skips its fade. The alpha test must stay.
                assert!(kills > usize::from(quad), "lost alpha test");
            } else if fixed {
                assert_eq!(kills, usize::from(quad), "{pixel} quad={quad}");
                assert_eq!(asm.matches("call void @dx.op.storeOutput").count(), 18);
            } else {
                assert!(kills > usize::from(quad), "{pixel} quad={quad}");
            }
        }
    }

    // A profile or saved trial setting must not select these shaders
    // when the next launch uses another adapter.
    if trial {
        for device in [0x73df, 0x7550] {
            emit::set_host_rdna3(device, "");
            assert!(!emit::rdna3_lod_trial());
            for (_, pixel) in PAIRS {
                assert_eq!(emit::rules_for(samples[pixel]), [0; 32], "{pixel}");
            }
        }
    }
}
