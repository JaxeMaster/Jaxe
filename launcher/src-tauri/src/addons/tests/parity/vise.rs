//! What a start does with VISE, multiplayer and what older versions left.

use serde_json::json;

use super::{API, Case};
use crate::addons::pins::{Pin, pins};
use crate::addons::tests::{Files, Pages};

/// The hash of "menyoo".
const MENYOO: &str = "bb888c3f086d8e01a295177f0e6ae5a0fd565a78795819fe039b303b4e05a7c8";

pub fn old_files(cases: &mut Vec<Case>, pages: &Pages) {
    let mut add = |name, files| cases.push(Case::new(name, "oldMods", pages, files));
    add(
        "menyoo taken out and the player's own library back",
        &[
            ("bin/dxgi.dll", "menyoo"),
            ("menyoo/dxgi.dll", "menyoo"),
            ("menyoo/x/y", ""),
            ("bin/menyooStuff/settings", ""),
            ("bin/yours/dxgi.dll", "mine"),
            ("bin/scripts/SprintEverywhere.luau", ""),
            ("bin/scripts/mine.luau", "mine"),
        ],
    );
    add(
        "menyoo is told by the hash it was copied with",
        &[
            ("bin/dxgi.dll", "menyoo"),
            ("bin/menyooStuff/jaxe-copy.txt", MENYOO),
            ("bin/scripts/x.luau", ""),
        ],
    );
    add(
        "a library that is not the launcher's stays",
        &[
            ("bin/dxgi.dll", "OptiScaler"),
            ("bin/menyooStuff/jaxe-copy.txt", MENYOO),
            ("bin/yours/dxgi.dll", "mine"),
        ],
    );
    add(
        "changed scripts stay when the shipped ones go",
        &[
            ("vise-scripts/autosave.luau", "a"),
            ("bin/scripts/autosave.luau", "a"),
            ("vise-scripts/earnedit.luau", "e"),
            ("bin/scripts/earnedit.luau", "changed"),
            ("vise-scripts/earnedit_icons/a.png", "i"),
            ("bin/scripts/earnedit_icons/a.png", "i"),
            ("bin/scripts/earnedit_icons/mine.png", "i"),
            ("vise-scripts/lib/earnedit_x.luau", "l"),
            ("bin/scripts/lib/earnedit_x.luau", "l"),
            ("vise-scripts/other.luau", "o"),
            ("bin/scripts/other.luau", "o"),
        ],
    );
    let mut add = |name, files| cases.push(Case::new(name, "oldSixm", pages, files));
    let live = [
        ("mods/sixm/sixm.dll", "s"),
        ("mods/sixm/log.txt", ""),
        ("mods/sixm_host.dll", "h"),
    ];
    let with = |more: Files<'static>| &*Vec::leak([more, &live].concat());
    add(
        "the official multiplayer goes but its logs stay",
        with(&[("sixm/version.txt", "p11.197\r\n"), ("sixm/mods/x", "")]),
    );
    add(
        "jaxe's own multiplayer stays",
        with(&[("sixm/version.txt", "v2026.12.24.1"), ("sixm/mods/x", "")]),
    );
    add("multiplayer of an unknown version goes", with(&[]));
    add(
        "without multiplayer nothing changes",
        &[("sixm/mods/x", ""), ("mods/sixm_host.dll", "h")],
    );
}

const BUNDLE: Files = &[
    ("B/xinput1_4.dll", "proxy 9"),
    ("B/vise_core.dll", "core 9"),
    ("B/ViceHook.dll", "hook 9"),
    ("B/vise-bundle.json", r#"{"version":"0.9.9"}"#),
    ("B/vise.ini", "[vise]\nenable_overlay = false\nlog = info\n"),
    ("B/plugins/vise-menu.asi", "menu 9"),
    ("B/plugins/vise-luau.asi", "luau 9"),
    ("B/plugins/vise-mnk.asi", "keyboard"),
    ("B/plugins/locales/de.json", "theirs"),
    ("B/plugins/locales/fr.json", "theirs"),
    ("B/profiles/1.json", "profile 9"),
    ("B/licenses/VISE.txt", "MIT"),
    ("B/scripts/lib/x.luau", "theirs"),
    ("B/scripts/examples/e.luau", ""),
    ("B/scripts/vise_trainer.luau", "trainer"),
    ("B/scripts/reminder.luau", "reminder"),
];
const ZIP: &str = "VISE-Runner-Bundle-0.9.9-windows-x64.zip";
/// An older copy that is installed and in use.
const HAVE: Files = &[
    ("vise/xinput1_4.dll", "proxy 8"),
    ("vise/vise_core.dll", "core 8"),
    ("vise/plugins/vise-menu.asi", "menu 8"),
    ("vise/profiles/1.json", "profile 8"),
    ("vise/version.txt", "v0.9.0\r\n"),
    ("vise/checked.txt", "x"),
    ("bin/xinput1_4.dll", "proxy 8"),
    ("bin/vise_core.dll", "core 8"),
    ("bin/plugins/vise-menu.asi", "menu 8"),
    ("bin/profiles/1.json", "old"),
];

fn newest_vise(pages: &Pages, tag: &str, sums: Option<&str>) -> Pages {
    let mut web = pages.clone();
    let right = web.sums(&[ZIP]);
    let release = web.release(&pins().vise.repo, tag, &[ZIP], Some(sums.unwrap_or(&right)));
    web.says(
        &format!("{API}/{}/releases/latest", pins().vise.repo),
        release,
    );
    web
}

pub fn vise(cases: &mut Vec<Case>, offline: &Pages) {
    offline.zip(ZIP, BUNDLE);
    let part: Vec<_> = BUNDLE
        .iter()
        .filter(|f| !f.0.contains("menu"))
        .copied()
        .collect();
    offline.zip("part.zip", &part);
    let v = &pins().vise;
    let online = newest_vise(offline, "v0.9.9", None);
    let held = newest_vise(offline, &v.held_back[0], None);
    let only = |pin: &Pin, file: &str| {
        let mut web = offline.clone();
        web.pinned(pin, file);
        web
    };
    let held_and = |pin: &Pin| {
        let mut web = held.clone();
        web.pinned(pin, ZIP);
        web
    };
    let mut no_api = online.clone();
    no_api
        .all
        .remove(&format!("{API}/{}/releases/latest", v.repo));
    let page = |tag: &str| format!("https://github.com/{}/releases/{tag}", v.repo);
    no_api.sends(&page("latest"), &page("tag/v0.9.9"));

    let with = |more: Files<'static>| &*Vec::leak([HAVE, more].concat());
    let mut add = |name, pages: &Pages, files| {
        cases.push(Case::new(name, "vise", pages, files));
        cases.len() - 1
    };
    add("VISE is installed for the first time", &online, &[]);
    add("VISE by its page when the API says no", &no_api, &[]);
    add("VISE is replaced by a newer one", &online, HAVE);
    add("VISE stays without a network", offline, HAVE);
    add("no VISE without a network", offline, &[]);
    add(
        "the pinned VISE when there is no newest",
        &only(&v.first, ZIP),
        &[],
    );
    add(
        "VISE stays when the download is another file",
        &newest_vise(offline, "v0.9.9", Some("")),
        HAVE,
    );
    add("a held back VISE is not taken over a good one", &held, HAVE);
    add(
        "in place of a held back VISE the good one is installed",
        &held_and(&v.instead),
        &[],
    );
    add(
        "a download without the menu leaves VISE as it is",
        &only(&v.first, "part.zip"),
        &[],
    );
    add(
        "an installed VISE that is held back is replaced",
        &held_and(&v.instead),
        with(&[("vise/version.txt", "v0.7.0")]),
    );
    add(
        "a VISE of an unknown release is replaced",
        &online,
        with(&[("vise/version.txt", "")]),
    );
    add(
        "VISE comes back after an install that stopped half way",
        offline,
        &[
            ("vise.old/xinput1_4.dll", "p"),
            ("vise.old/vise_core.dll", "c"),
            ("vise.old/plugins/vise-menu.asi", "m"),
            ("vise.old/version.txt", "v0.8.0"),
        ],
    );
    add(
        "another mod's proxy stays and keeps VISE out",
        offline,
        with(&[("bin/xinput1_4.dll", "another mod")]),
    );
    add(
        "another mod's core stays and keeps VISE out",
        offline,
        with(&[("bin/vise_core.dll", "another mod")]),
    );
    add(
        "the player's scripts, languages and settings stay",
        &online,
        with(&[
            ("bin/scripts/mine.luau", "mine"),
            ("bin/scripts/lib/x.luau", "mine"),
            ("bin/plugins/locales/de.json", "mine"),
            (
                "bin/plugins/vise-menu-settings.json",
                r#"{"ui":{"toggle_vk":117},"b":1}"#,
            ),
            (
                "bin/vise.ini",
                "; mine\r\n[vise]\r\nenable_luau_watch=false\r\n[x]\r\n",
            ),
        ]),
    );
    add(
        "settings without a section get one",
        &online,
        with(&[("bin/vise.ini", "a = 1\n")]),
    );
    add(
        "the rebuilt core goes with its own release",
        offline,
        with(&[
            ("vise/vise-bundle.json", r#"{"version":"0.4.0"}"#),
            ("vise-patched/vise_core.dll", "rebuilt core"),
            ("vise-patched/vise-menu-0.6.0.asi", "rebuilt menu"),
        ]),
    );
    add(
        "the rebuilt menu goes with its own release",
        offline,
        with(&[
            ("vise/vise-bundle.json", r#"{"version":"0.6.0"}"#),
            ("vise-patched/vise_core.dll", "rebuilt core"),
            ("vise-patched/vise-menu-0.6.0.asi", "rebuilt menu"),
            ("bin/vise_core.dll", "rebuilt core"),
        ]),
    );
    let recent = add("VISE is not looked for again within hours", &online, HAVE);
    let off = add("VISE is taken out when it is off", offline, HAVE);
    let other = add(
        "another mod's proxy stays when VISE is off",
        offline,
        with(&[("bin/xinput1_4.dll", "another mod")]),
    );
    cases[recent].fresh.push("vise/checked.txt");
    cases[off].args = json!({ "on": false });
    cases[other].args = json!({ "on": false });
}

pub fn menu_keys(cases: &mut Vec<Case>, pages: &Pages) {
    let file = "bin/plugins/vise-menu-settings.json";
    let profiles = [
        (
            "key: the previous launcher's F5",
            r#"{"ui":{"toggle_vk":116}}"#,
        ),
        (
            "key: F5 in a richer profile",
            r#"{"ui":{"toggle_vk":116,"x":1}}"#,
        ),
        ("key: F6", r#"{"ui":{"toggle_vk":117}}"#),
        (
            "key: Home at the root",
            r#"{"toggle_vk":36,"x":12345678901234567890}"#,
        ),
        ("key: another", r#"{"ui":{"toggle_vk":80}}"#),
        ("key: too large", r#"{"ui":{"toggle_vk":255}}"#),
        ("key: a text", r#"{"ui":{"toggle_vk":"45"}}"#),
        ("key: a fraction", r#"{"ui":{"toggle_vk":45.5}}"#),
        (
            "key: none in ui",
            "{ \"bookmarks\": [1.50, 1e3], \"ui\" : { \"scale\": 1.0 } }\n",
        ),
        ("key: none and an empty ui", r#"{"ui":{ }}"#),
        ("key: none at the root", " {\"scale\": 1.0}"),
        ("key: an empty object", "{}"),
        ("key: ui is a list", r#"{"ui":[]}"#),
        ("key: ui is null", r#"{"ui":null}"#),
        ("key: a list", "[]"),
        ("key: broken", r#"{"ui":{"scale":1"#),
        ("key: empty", ""),
        (
            "key: another ui first",
            r#"{"a":{"ui":{"b":1}},"ui":{"c":1}}"#,
        ),
    ];
    cases.push(Case::new(
        "key: no profile",
        "menuKey",
        pages,
        &[("bin/plugins/x", "")],
    ));
    for (name, text) in profiles {
        for version in ["v0.9.0", "v0.9.10"] {
            let name = String::leak(format!("{name} with {version}"));
            let files = Vec::leak(vec![(file, text), ("vise/version.txt", version)]);
            cases.push(Case::new(name, "menuKey", pages, files));
        }
    }
    let envs = json!([
        {}, { "JAXE_QUICKSAVE": "1" }, { "JAXE_QUICKSAVE": "0" }, { "JAXE_NO_MODS": "1" }, { "JAXE_DRIVE_BENCH": "1" },
        { "JAXE_INPUT_SCRIPT": "x" }, { "JAXE_INPUT_SCRIPT": "" },
    ]);
    let mut add = |name, files, on: &[&'static str], vise: bool| {
        let mut case = Case::new(name, "quicksave", pages, files);
        case.on = on.to_vec();
        case.args = json!({ "envs": envs, "vise": vise });
        cases.push(case);
        cases.len() - 1
    };
    const F5: (&str, &str) = (
        "bin/plugins/vise-menu-settings.json",
        r#"{"ui":{"toggle_vk":116,"scale":1.5}}"#,
    );
    const F6: (&str, &str) = (
        "bin/plugins/vise-menu-settings.json",
        r#"{"ui":{"toggle_vk":117}}"#,
    );
    const F8: (&str, &str) = (
        "bin/plugins/vise-menu-settings.json",
        r#"{"ui":{"toggle_vk":119}}"#,
    );
    const DLL: (&str, &str) = ("mods/quicksave.dll", "");
    add(
        "quicksave with the menu on another key",
        &[DLL, F8],
        &["Mods"],
        true,
    );
    add(
        "quicksave with the menu on its key",
        &[DLL, F6],
        &["Mods"],
        true,
    );
    add(
        "quicksave with a menu whose key is not known",
        &[DLL],
        &["Mods"],
        true,
    );
    add("quicksave without the menu", &[DLL, F6], &["Mods"], false);
    add("quicksave without its file", &[F8], &["Mods"], true);
    add(
        "quicksave in multiplayer",
        &[DLL, F8],
        &["Mods", "Multiplayer"],
        true,
    );
    add("quicksave without mods", &[DLL, F8], &["Mods=Off"], true);
    add(
        "quicksave with the menu on its other key",
        &[DLL, F5],
        &["Mods"],
        true,
    );
    let benches = [
        ("1", "quicksave in a benchmark"),
        ("custom", "quicksave in a benchmark of one's own"),
    ];
    let benches = benches.map(|(kind, name)| (kind, add(name, &[DLL, F8], &["Mods"], true)));
    for (kind, case) in benches {
        cases[case].args["bench"] = json!(kind);
    }
}

pub fn multiplayer(cases: &mut Vec<Case>, offline: &Pages) {
    for (file, text) in [("sixm.dll", "s2"), ("sixm_host.dll", "h2")] {
        std::fs::write(offline.dir.join(file), text).unwrap();
    }
    let repo = &pins().sixm.repo;
    let list = format!("{API}/{repo}/releases?per_page=40");
    let files = ["sixm.dll", "sixm_host.dll"];
    let web = |tag: &str, sums: Option<&str>| {
        let mut web = offline.clone();
        let release = web.release(repo, tag, &files, sums);
        web.says(
            &list,
            format!(r#"[{{"tag_name":"v2027.01.01.1","assets":[]}},{release}]"#),
        );
        web
    };
    let online = web("v2026.12.24.1", Some(&offline.sums(&files)));
    let mut no_api = online.clone();
    no_api.all.remove(&list);
    let page = format!("https://github.com/{repo}/releases");
    no_api.sends(
        &format!("{page}/latest"),
        &format!("{page}/tag/v2026.12.24.1"),
    );

    const HAVE: Files = &[
        ("sixm/mods/sixm_host.dll", "h1"),
        ("sixm/mods/sixm/sixm.dll", "s1"),
        ("sixm/version.txt", "v2026.12.01.1"),
        ("mods/sixm/settings.ini", "mine"),
    ];
    const LIVE: Files = &[
        ("mods/sixm/sixm.dll", "from the game"),
        ("mods/sixm_host.dll", "h1"),
    ];
    let both: &'static [_] = Vec::leak([HAVE, LIVE].concat());
    let mut add = |name, pages: &Pages, files| {
        cases.push(Case::new(name, "sixm", pages, files));
        cases.len() - 1
    };
    add("multiplayer is fetched the first time", &online, &[]);
    add(
        "multiplayer by its page when the API says no",
        &no_api,
        HAVE,
    );
    add(
        "multiplayer by GitHub's own hash",
        &web("v2026.12.24.1", None),
        HAVE,
    );
    add(
        "the newest multiplayer is not fetched again",
        &web("v2026.12.01.1", None),
        both,
    );
    add("multiplayer stays without a network", offline, HAVE);
    add(
        "no multiplayer without a network",
        offline,
        &[("mods/sixm_host.dll", "h1")],
    );
    let wrong = format!("{}  sixm.dll\n", "0".repeat(64));
    add(
        "multiplayer stays when a file is another one",
        &web("v2026.12.24.1", Some(&wrong)),
        both,
    );
    let newer = add(
        "a newer file that the game fetched itself stays",
        offline,
        both,
    );
    let off = add("multiplayer is taken out when it is off", offline, both);
    let newest = web("v2026.12.24.1", Some(&offline.sums(&files)));
    let folder = ("sixm/version.txt/x", "");
    add(
        "multiplayer is replaced although its release cannot be noted",
        &newest,
        Vec::leak([&HAVE[..2], &[folder], LIVE].concat()),
    );
    add(
        "a first multiplayer whose release cannot be noted",
        &newest,
        Vec::leak(vec![folder]),
    );
    cases[newer].fresh.push("mods/sixm/sixm.dll");
    cases[off].args = json!({ "on": false });
}
