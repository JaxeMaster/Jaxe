//! The engine that runs, and the command line.

use serde_json::json;

use super::*;
use crate::cli::{Line, PortableSave};
use crate::start::engine::{select_engine, wants_package};

#[test]
fn the_same_engine_runs_and_the_command_line_means_the_same() {
    let mut cases = vec![];
    let mut engines = vec![];
    let blank = defaults(&[]);
    let mut n = 0;
    for pick in ["Auto", "auto", "Newest", "RX 6000 build"] {
        for generation in [Gen::Rdna2, Gen::Rdna3, Gen::Polaris, Gen::Other] {
            for (old, version) in [
                (false, None),
                (false, Some("3")),
                (true, None),
                (true, Some("2")),
                (true, Some(" 3\r\n")),
            ] {
                for bench in [false, true] {
                    let place = Place::new(&format!("start-engine-{n}"));
                    n += 1;
                    if old {
                        place.file("jaxe/bin/jaxe-rx6000.exe", "old");
                    }
                    if let Some(version) = version {
                        place.file("jaxe/bin/jaxe-rx6000.ver", version);
                    }
                    let ctx = place.ctx(Options::default());
                    let hw = hardware("Test GPU", generation, 12, 32);
                    let more = json!({ "pick": pick, "bench": bench, "hardware": told(&hw) });
                    cases.push(case(&ctx, "Engine", &blank, more));
                    let settings = defaults(&[("Engine", pick)]);
                    let run = if bench {
                        Run::Bench { custom: false }
                    } else {
                        Run::Play
                    };
                    let engine = select_engine(&ctx.install, &hw, &settings, run);
                    let package = wants_package(&hw, &settings, run);
                    engines.push((
                        place,
                        json!({ "old": engine == ctx.install.rx6000_engine(), "package": package }),
                    ));
                }
            }
        }
    }
    let lines = [
        "",
        "-NoGui",
        "-nogui",
        "-N",
        "-No -T 60",
        "-Tune 60",
        "-Tune:60",
        "-tune: 45",
        "60",
        "-Tune 59.6",
        "-Tune 2.5",
        "-Tune 3.5",
        "-Tune 0x3C",
        "-Tune -5",
        "-Tune",
        "-Tune -NoGui",
        "-Tune x",
        "-Tune 9999999999",
        "-Tune ' 60 '",
        "-Tune 1e2",
        "-Tune ''",
        "-NoGui:$false",
        "-NoGui:$true",
        "-Foo",
        "-Mesh",
        "-MeshG",
        "-MeshLane -MeshGuard",
        "-NoGui -NoGui",
        "-B -I -R",
        "-P Export",
        "-PortableSave restore",
        "-PortableSave Other",
        "-PortableSave",
        "-Pr",
        "-SaveIdentity abc -NoGui",
        "-SaveIdentity",
        "-S ''",
        "60 abc Export",
        "abc",
        "-Tune 0 abc Restore",
        "60 abc Export more",
        "-SaveIdentity abc 60 Export",
        "-NoGui 60",
        // Only this launcher has it, and looks for it before it reads the others (`cli::mcp`).
        "-Mcp Read",
    ];
    let first = cases.len();
    cases.extend(
        lines.map(|line| json!({ "kind": "Line", "line": line, "root": "none", "settings": [] })),
    );
    let answers = ask(&cases);
    for ((theirs, (_, ours)), case) in answers.iter().zip(&engines).zip(&cases) {
        assert_eq!(&theirs["answer"], ours, "{case}");
    }
    for (theirs, line) in answers[first..].iter().zip(lines) {
        let words = line
            .split(' ')
            .filter(|word| !word.is_empty())
            .map(|word| word.replace("''", ""));
        let words: Vec<_> = if line.contains("' 60 '") {
            vec!["-Tune".to_owned(), " 60 ".to_owned()]
        } else {
            words.collect()
        };
        let ours = Line::parse(words).map(|line| {
            let o = &line.options;
            let on = |on: bool| if on { "True" } else { "False" };
            let portable = match line.portable_save {
                Some(PortableSave::Export) => "Export",
                Some(PortableSave::Restore) => "Restore",
                None => "",
            };
            json!({
                "NoGui": on(o.no_gui), "Tune": line.tune.to_string(), "Benchmark": on(line.benchmark),
                "IrradianceLimit": on(o.irradiance_limit), "MeshGuardTest": on(o.mesh_guard_test), "MeshLaneTest": on(o.mesh_lane_test),
                "Rx6700Test": on(o.rx6700_test), "SaveIdentity": line.save_identity, "PortableSave": portable,
                "PreviewLaunch": on(line.preview_launch),
            })
        });
        match ours {
            Ok(ours) => {
                let theirs = theirs["answer"]
                    .as_object()
                    .unwrap_or_else(|| panic!("{line}: {theirs}"));
                for (name, value) in ours.as_object().unwrap() {
                    // Tune never has a window. Here that is one switch.
                    if name == "NoGui" && theirs["Tune"] != "0" {
                        continue;
                    }
                    assert!(
                        theirs[name]
                            .as_str()
                            .unwrap()
                            .eq_ignore_ascii_case(value.as_str().unwrap()),
                        "{line}: {name}"
                    );
                }
            }
            Err(_) => assert!(theirs["error"].is_string(), "{line}: {theirs}"),
        }
    }
}
