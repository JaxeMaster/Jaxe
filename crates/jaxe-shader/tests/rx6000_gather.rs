//! Offline translation and D3D12 checks with private classified gather containers.
//! The translator models RDNA2. Driver acceptance covers only the installed card.
#![cfg(all(windows, feature = "host"))]

use jaxe_shader::emit::{self, host::Host, validator::Validator};
use std::{fs, path::PathBuf, process::Command};

const IDS: [&str; 3] = ["776d835da5ffa646", "87df99711607dd60", "8a7b68076089f7a8"];

#[test]
#[ignore = "requires JAXE_TEST_CONTAINERS, DXIL validator and D3D12"]
fn classified_gathers_keep_bindings_and_other_programs() {
    // Translation switches are read once per process.
    if std::env::var_os("JAXE_TEST_GATHER_CHILD").is_some() {
        translate();
        return;
    }
    let run = |enabled: bool, rdna2: bool, mask: &str| {
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "classified_gathers_keep_bindings_and_other_programs",
                "--nocapture",
            ])
            .env(
                "JAXE_TEST_GATHER_CHILD",
                if rdna2 { "rdna2" } else { "other" },
            )
            .env("JAXE_RX6000_GATHER_OPT", if enabled { "1" } else { "0" })
            .env("JAXE_RX6000_LIVE_LANES", "1")
            .env("JAXE_HEAP_FIRST_LANE", "1")
            .env("JAXE_SHADER_OPT", mask)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let stdout = String::from_utf8(result.stdout).unwrap();
        let rows: Vec<_> = stdout
            .lines()
            .filter(|s| s.starts_with("gather "))
            .map(|s| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
            .collect();
        assert_eq!(rows.len(), IDS.len(), "{stdout}");
        rows
    };
    let base = run(false, true, "196863");
    let trial = run(true, true, "196863");
    for i in 0..2 {
        assert_eq!(trial[i][1], IDS[i]);
        assert_eq!(trial[i][2], base[i][2], "bindings");
        assert_ne!(trial[i][3], base[i][3], "cache rule");
        assert_ne!(trial[i][4], base[i][4], "DXIL");
    }
    assert_eq!(trial[2], base[2], "adjacent gather after both trials");
    for (rdna2, mask) in [(false, "196863"), (true, "255")] {
        assert_eq!(run(true, rdna2, mask), run(false, rdna2, mask));
    }
}

fn translate() {
    let rdna2 = std::env::var("JAXE_TEST_GATHER_CHILD").unwrap() == "rdna2";
    emit::set_host_amd(true);
    emit::set_host_rdna(true);
    emit::set_host_rdna2(rdna2);
    emit::set_host_rx6000(rdna2);
    emit::set_rx6000_gather_opt(std::env::var("JAXE_RX6000_GATHER_OPT").as_deref() == Ok("1"));
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    let host = Host::new().unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    let dir = PathBuf::from(std::env::var_os("JAXE_TEST_CONTAINERS").unwrap());
    for id in IDS {
        let input = fs::read(dir.join(format!("{id}.compute.cdxil"))).unwrap();
        assert_eq!(&blake3::hash(&input).to_hex()[..16], id);
        let rules = blake3::Hash::from(emit::rules_for(&input));
        let mut shader = emit::translate(&input).unwrap();
        validator.validate(&mut shader.dxil.clone()).unwrap();
        host.compute_pipeline(&shader).unwrap();
        let bytes = std::mem::take(&mut shader.dxil);
        let bindings = blake3::hash(format!("{shader:?}").as_bytes());
        println!("gather {id} {bindings} {rules} {}", blake3::hash(&bytes));
    }
}
