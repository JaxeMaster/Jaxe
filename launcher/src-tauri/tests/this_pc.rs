//! What the launcher finds out about the PC it runs on, compared with what the functions of `release/jaxe.ps1` find out
//! on the same PC (through `tools/this-pc.ps1`). The rules behind it are compared in `hardware.rs`, on made-up PCs.
//!
//! With `JAXE_TEST_ENGINE` set to a `jaxe.exe`, its check of the graphics card is compared as well.
#![cfg(windows)]

use std::process::Command;

use jaxe_launcher::hardware::rebar::{self, Boot, State};
use jaxe_launcher::hardware::{self, Hardware, detect, read};
use jaxe_launcher::testing;
use jaxe_launcher::text;
use jaxe_launcher::text::Text;
use serde_json::{Value, json};

fn show(hardware: &Hardware) -> Value {
    let layout = hardware.cpu_layout.as_ref().map(|l| {
        let numbers = [
            l.cores,
            l.threads,
            l.fast,
            l.fast_threads,
            l.classes,
            l.middle,
        ];
        numbers.map(|n| n.to_string()).join(",")
    });
    let adapters = hardware.adapters.iter();
    let adapters: Vec<_> = adapters
        .map(|a| [&*a.name, &a.pnp_id, &a.driver, &a.driver_date].join("|"))
        .collect();
    json!({
        "gpu": hardware.gpu, "generation": hardware.generation, "isAmd": hardware.is_amd, "driver": hardware.driver,
        "vramGb": hardware.vram_gb, "classicVramGb": hardware.classic_vram_gb.unwrap_or(0), "ramGb": hardware.ram_gb,
        "ramNotice": hardware.ram_notice.unwrap_or(""), "threads": hardware.threads, "cpu": hardware.cpu,
        "cpuVendor": hardware.cpu_vendor, "cpuLayout": layout.unwrap_or_default(), "adapters": adapters,
    })
}

#[test]
fn this_pc_is_the_same_in_both_launchers() {
    let test = testing::ctx("this-pc");
    let engine = std::env::var_os("JAXE_TEST_ENGINE");
    let report = engine.map(|engine| {
        let output = Command::new(engine)
            .arg("gpu-probe")
            .env("VK_LOADER_LAYERS_DISABLE", "~implicit~")
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    });
    let mut arguments = vec![];
    let file = test.file("report.txt", report.as_deref().unwrap_or_default());
    if report.is_some() {
        arguments = vec!["-Report", file.to_str().unwrap()];
    }
    let theirs = testing::script("this-pc.ps1", &arguments);
    let theirs: Value = serde_json::from_str(&theirs).unwrap();

    let found = detect::hardware(&read::readings());
    assert!(!found.gpu.is_empty() && found.ram_gb > 0 && found.threads > 0);
    let system = read::system();
    let boot = match system.boot {
        Boot::Unknown => "Unknown",
        Boot::Legacy => "Legacy BIOS",
        Boot::Uefi => "UEFI",
    };
    let screen = hardware::screen();
    let mut classic = found.clone();
    if let Some(gb) = classic.classic_vram_gb.filter(|gb| *gb > 0) {
        classic.vram_gb = gb;
    }
    let details = report.map(|report| {
        let probe = rebar::parse(&report, &text!("app.ok")).expect("a report");
        let today = chrono::Local::now().date_naive();
        let details = rebar::details(&probe, &system, &found, today);
        let state = match probe.state {
            State::Full => "full",
            State::Partial => "partial",
            State::Limited => "limited",
            State::Shared => "shared",
            State::Nonlocal => "nonlocal",
            State::Likely => "likely",
            State::Unknown => "unknown",
        };
        let after = rebar::correct(&found, &probe);
        let tip: Vec<_> = details.tip.iter().map(Text::english).collect();
        json!({
            "state": state, "label": details.label.english(), "tip": tip.join("\n"), "changed": after.is_some(),
            "after": show(after.as_ref().unwrap_or(&found)),
        })
    });
    let ours = json!({
        "read": show(&found), "classic": show(&classic),
        "system": format!("{}|{}|{boot}", system.build, system.windows),
        "screen": format!("{}x{}", screen.width, screen.height), "hdr": hardware::hdr(), "details": details,
    });
    for (name, ours) in ours.as_object().unwrap() {
        assert_eq!(&theirs[name], ours, "PowerShell's, then ours, for {name}");
    }
}
