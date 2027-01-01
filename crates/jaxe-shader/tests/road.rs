//! Real shader inputs stay in the private fixture directory.
#![cfg(windows)]
use jaxe_shader::emit::{self, validator::Validator};
use std::process::Command;

#[test]
#[ignore = "requires JAXE_TEST_CONTAINERS and the DXIL validator"]
fn road_gradients_change_only_the_target_and_preserve_bindings() {
    if std::env::var_os("JAXE_TEST_ROAD_CHILD").is_some() {
        let dir = std::path::PathBuf::from(std::env::var_os("JAXE_TEST_CONTAINERS").unwrap());
        emit::set_host_amd(true);
        emit::set_host_rdna(true);
        emit::set_host_rdna2(std::env::var("JAXE_SHADER_OPT").unwrap() == "196863");
        emit::set_host_max_wave(64);
        emit::set_host_native_16bit(true);
        emit::set_view_heap_limit(999_999);
        emit::set_view_title_limit(606_782);
        let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
        for hash in ["d4f7cbbbf181e452", "a09dcf112c9345a7"] {
            let input = std::fs::read(dir.join(format!("{hash}.pixel.cdxil"))).unwrap();
            assert!(blake3::hash(&input).to_hex().starts_with(hash));
            let mut shader = emit::translate(&input).unwrap();
            let mut bytes = std::mem::take(&mut shader.dxil);
            validator.validate(&mut bytes).unwrap();
            println!(
                "result {hash} {} {} {}",
                blake3::hash(format!("{shader:?}").as_bytes()),
                blake3::Hash::from(emit::rules_for(&input)),
                blake3::hash(&bytes)
            );
        }
        return;
    }
    for mask in ["16716031", "196863", "33493247"] {
        let run = |setting: Option<&str>| {
            let mut p = Command::new(std::env::current_exe().unwrap());
            p.args([
                "--ignored",
                "--exact",
                "road_gradients_change_only_the_target_and_preserve_bindings",
                "--nocapture",
            ])
            .env("JAXE_TEST_ROAD_CHILD", "1")
            .env("JAXE_SHADER_OPT", mask)
            .env_remove("JAXE_ROAD_GRADIENTS");
            if let Some(value) = setting {
                p.env("JAXE_ROAD_GRADIENTS", value);
            }
            let out = p.output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let text = String::from_utf8(out.stdout).unwrap();
            let rows: Vec<Vec<String>> = text
                .lines()
                .filter(|l| l.starts_with("result "))
                .map(|l| l.split_whitespace().map(str::to_owned).collect())
                .collect();
            assert_eq!(rows.len(), 2);
            rows
        };
        let (off, auto) = (run(Some("0")), run(Some("auto")));
        let default = run(None);
        let protected = run(Some("protected"));
        assert_eq!(default, protected, "default road sampling, mask {mask}");
        assert_eq!(auto, run(Some("1")), "legacy gradient mode, mask {mask}");
        assert_eq!(auto[1], protected[1], "unrelated shader, mask {mask}");
        assert_eq!(auto[0][2], protected[0][2], "root layout, mask {mask}");
        assert_ne!(auto[0][3], protected[0][3], "stale protected key, mask {mask}");
        assert_ne!(auto[0][4], protected[0][4], "no protected reads, mask {mask}");
        assert_eq!(off[1], auto[1], "changed unrelated shader, mask {mask}");
        assert_eq!(off[0][2], auto[0][2], "bindings, mask {mask}");
        assert_ne!(off[0][3], auto[0][3], "stale key, mask {mask}");
        assert_ne!(off[0][4], auto[0][4], "unchanged DXIL, mask {mask}");
    }
}
