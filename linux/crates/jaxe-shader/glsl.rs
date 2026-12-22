use std::path::PathBuf;
use std::process::Command;

pub fn compile(name: &str, source: &str, args: &[&str], defines: &[&str]) -> Vec<u8> {
    let dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let raw = dir.join(format!("{name}.raw.spv"));
    let status = Command::new("glslangValidator")
        .args(["-V", "--target-env", "vulkan1.3"])
        .args(args)
        .args(defines)
        .args([source, "-o"])
        .arg(&raw)
        .status()
        .expect("install glslangValidator (glslang-tools on Debian and Ubuntu, glslang on Arch and Fedora)");
    assert!(status.success(), "could not compile {source} ({name})");
    std::fs::read(raw).unwrap()
}
