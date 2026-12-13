//! The build's name for the co-op panel's title (`CO-OP host - NAME`), so a look at the
//! game says which build runs: `JAXE_COOP_LABEL` when the build is made with it (as
//! `NPC Speech v1.0`), else the branch and commit it was built from (`coop b856f4e`, with
//! `+` when files differ from that commit).

use std::path::PathBuf;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn main() {
    println!("cargo:rerun-if-env-changed=JAXE_COOP_LABEL");
    println!("cargo:rerun-if-changed=src");
    if let Some(dir) = git(&["rev-parse", "--git-dir"]) {
        println!(
            "cargo:rerun-if-changed={}",
            PathBuf::from(&dir).join("HEAD").display()
        );
    }
    let label = std::env::var("JAXE_COOP_LABEL")
        .ok()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty());
    let label = label.or_else(|| {
        let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"])?;
        if let (Some(common), false) = (git(&["rev-parse", "--git-common-dir"]), branch == "HEAD") {
            println!(
                "cargo:rerun-if-changed={}",
                PathBuf::from(common)
                    .join("refs")
                    .join("heads")
                    .join(&branch)
                    .display()
            );
        }
        let commit = git(&["rev-parse", "--short=7", "HEAD"])?;
        let dirty =
            git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
        Some(format!("{branch} {commit}{}", if dirty { "+" } else { "" }))
    });
    println!(
        "cargo:rustc-env=JAXE_COOP_BUILD_LABEL={}",
        label.unwrap_or_default()
    );
}
