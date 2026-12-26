//! Kerosene, packages, the radio, the catalogue and the order of mods.

use serde_json::json;

use super::{API, Case};
use crate::addons::catalog;
use crate::addons::pins::{Pin, pins};
use crate::addons::tests::{Files, Pages};

pub fn packages(cases: &mut Vec<Case>, offline: &Pages) {
    let k = &pins().kerosene;
    let release = [
        ("mods/ViceHook.dll", "host 2"),
        ("mods/Kerosene.asi", "menu 2"),
        ("mods/Kerosene/themes/a", "theirs"),
        ("mods/Kerosene/settings.ini", "theirs"),
        ("README.md", ""),
    ];
    offline.zip("kerosene.zip", &release);
    offline.zip("half.zip", &release[1..]);
    let online = |file: &str| {
        let mut web = offline.clone();
        web.pinned(&k.file, file);
        web
    };
    const HAVE: Files = &[
        ("kerosene/mods/ViceHook.dll", "host 1"),
        ("kerosene/mods/Kerosene.asi", "menu 1"),
        ("kerosene/mods/Kerosene/themes/a", "theirs 1"),
        ("kerosene/version.txt", "v0.1"),
        ("mods/Kerosene/settings.ini", "mine"),
        ("mods/Kerosene/mine", "mine"),
        ("mods/ViceHook.dll", "host 1"),
        ("mods/Kerosene.asi", "older"),
        ("mods/other.dll", "mine"),
    ];
    let with = |more: Files<'static>| &*Vec::leak([HAVE, more].concat());
    let current = with(Vec::leak(vec![("kerosene/version.txt", &*k.tag)]));
    let old = HAVE
        .iter()
        .take(4)
        .map(|(p, t)| (&*String::leak(p.replace("kerosene/", "kerosene.old/")), *t));
    let mut add = |name, pages: &Pages, files| {
        cases.push(Case::new(name, "kerosene", pages, files));
        cases.len() - 1
    };
    add(
        "Kerosene is fetched the first time",
        &online("kerosene.zip"),
        &[],
    );
    add(
        "Kerosene is replaced by the pinned release",
        &online("kerosene.zip"),
        HAVE,
    );
    add("an older Kerosene is used without a network", offline, HAVE);
    add(
        "no Kerosene without a network",
        offline,
        &[("mods/other.dll", "mine")],
    );
    add(
        "Kerosene stays when the download is not whole",
        &online("half.zip"),
        HAVE,
    );
    add("the pinned Kerosene is not fetched again", offline, current);
    add(
        "the rebuilt menu takes the place of Kerosene's own",
        offline,
        with(&[("kerosene-patched/Kerosene.asi", "rebuilt")]),
    );
    add(
        "Kerosene comes back after an install that stopped half way",
        offline,
        Vec::leak(old.collect()),
    );
    let off = add("Kerosene is taken out when it is off", offline, HAVE);
    cases[off].args = json!({ "on": false });

    let mut add = |name, names: &[&str], files| {
        let mut case = Case::new(name, "package", offline, files);
        case.args = json!({ "files": names });
        cases.push(case);
    };
    let both = ["a.dll", "b.dll"];
    add(
        "a package replaces its files together",
        &both,
        &[
            ("from/a.dll", "1"),
            ("from/b.dll", "2"),
            ("to/a.dll", "old"),
            ("to/c", "kept"),
        ],
    );
    add(
        "a package without one of its files changes nothing",
        &both,
        &[("from/a.dll", "1"), ("to/a.dll", "old")],
    );
    add(
        "a package whose second file has no room changes nothing",
        &both,
        &[
            ("from/a.dll", "1"),
            ("from/b.dll", "2"),
            ("to/a.dll", "old"),
            ("to/b.dll/x", ""),
        ],
    );

    let station = [
        ("Radio/station.asi", "plugin 2"),
        ("Radio/station/index.lsix", "index 2"),
        ("Radio/station/radio.ini", "theirs"),
        ("Radio/station/youtube.txt", "theirs"),
        ("readme.txt", ""),
    ];
    offline.zip("radio.zip", &station);
    offline.zip(
        "radio-two.zip",
        &[&station[..], &[("other.asi", "")]].concat(),
    );
    let mut add = |name, file: Option<&str>, files| {
        let mut web = offline.clone();
        if let Some(file) = file {
            web.pinned(&pins().radio, file);
        }
        cases.push(Case::new(name, "radio", &web, files));
    };
    const MINE: Files = &[
        ("bin/plugins/station.asi", "plugin 1"),
        ("bin/plugins/station/index.lsix", "index 1"),
        ("bin/plugins/station/radio.ini", "mine"),
        ("bin/plugins/station/music/song.mp3", "mine"),
    ];
    add("the radio is installed", Some("radio.zip"), &[]);
    add(
        "the radio is replaced and the player's music stays",
        Some("radio.zip"),
        MINE,
    );
    add(
        "the radio stays when the download is packed differently",
        Some("radio-two.zip"),
        MINE,
    );
    add("the radio stays without a network", None, MINE);
}

const GARAGE: Files = &[
    (
        "addons/AddGarage/files/bin/plugins/ViceGarage.asi",
        "garage 1",
    ),
    ("addons/AddGarage/version.txt", "v1"),
    ("bin/plugins/ViceGarage.asi", "garage 1"),
];
const NET: Files = &[
    ("addons/AddViceNet/files/bin/plugins/ViceNet.asi", "net 1"),
    ("addons/AddViceNet/files/bin/plugins/net.ini", "theirs"),
    ("addons/AddViceNet/files/bin/scripts/gone.luau", "gone"),
    ("addons/AddViceNet/version.txt", "1.0"),
    ("addons/AddViceNet/checked.txt", ""),
    ("bin/plugins/ViceNet.asi", "net 1"),
    ("bin/scripts/gone.luau", "gone"),
    ("bin/plugins/net.ini", "mine"),
    ("bin/scripts/vicenet_ui.luau", "made in play"),
];

pub fn mods(cases: &mut Vec<Case>, offline: &Pages) {
    let find = |key: &str| catalog::find(key).unwrap();
    let mut online = offline.clone();
    let mut offer = |key: &str, tag: &str, file: &str, files: Files| {
        online.zip(file, files);
        let release = online.release(&find(key).repo, tag, &[file], None);
        let url = format!("{API}/{}/releases?per_page=10", find(key).repo);
        online.says(&url, format!("[{release}]"));
    };
    offer(
        "AddGarage",
        "v2",
        "ViceGarage-Suite.zip",
        &[("ViceGarage.asi", "garage 2"), ("about/ViceGarage.asi", "")],
    );
    offer(
        "AddViceNet",
        "2.0",
        "ViceNet-2.0-vise.zip",
        &[
            ("V/bin/plugins/ViceNet.asi", "net 2"),
            ("V/bin/scripts/lib/n.luau", "n"),
            ("V/bin/plugins/net.ini", "theirs"),
            ("V/README", ""),
        ],
    );
    offer(
        "AddLeonida",
        "v1",
        "Leonida-Exchange-1.0-win64.zip",
        &[("somewhere/else.luau", "")],
    );
    offer(
        "AddProne",
        "v2",
        "prone-firing.zip",
        &[("prone-firing.asi", "prone 2")],
    );
    let prone = find("AddProne").pin.as_ref().unwrap();
    let mut pinned = offline.clone();
    pinned.zip("prone-1.zip", &[("prone-firing.asi", "prone 1")]);
    pinned.pinned(
        &Pin {
            url: prone.url.clone(),
            sha: prone.sha.clone(),
        },
        "prone-1.zip",
    );

    let mut add = |name, call, pages: &Pages, files, on: &[&'static str]| {
        let mut case = Case::new(name, call, pages, files);
        case.on = [&["ModMenu", "Mods"], on].concat();
        cases.push(case);
        cases.len() - 1
    };
    add(
        "a mod is fetched at the first start",
        "mods",
        &online,
        &[],
        &["AddViceNet"],
    );
    add(
        "a mod that cannot be fetched is named",
        "mods",
        offline,
        &[],
        &["AddLeonida"],
    );
    add(
        "a mod that is packed differently is named",
        "mods",
        &online,
        &[],
        &["AddLeonida"],
    );
    add(
        "a mod that is off is taken out and changed settings stay",
        "mods",
        offline,
        NET,
        &[],
    );
    add(
        "a mod is put in without a look for a newer one",
        "mods",
        &online,
        NET,
        &["AddViceNet"],
    );
    add(
        "a mod is replaced by its newer release",
        "mods",
        &online,
        NET,
        &["AddViceNet", "AddAutoUpdate"],
    );
    add(
        "a mod stays when its newer release cannot be had",
        "mods",
        offline,
        NET,
        &["AddViceNet", "AddAutoUpdate"],
    );
    add(
        "a copy put in by hand is kept beside the mod",
        "mods",
        &online,
        &[("bin/plugins/ViceNet.asi", "by hand")],
        &["AddViceNet"],
    );
    add(
        "the pinned release is used the first time",
        "mods",
        &pinned,
        &[],
        &["AddProne"],
    );
    add(
        "nothing is said about a mod that is on by default",
        "mods",
        offline,
        &[],
        &["AddProne"],
    );
    add(
        "a preinstalled file that is not the right one is not used",
        "mods",
        &pinned,
        &[("preinstalled/AddProne.zip", "x")],
        &["AddProne"],
    );
    let no_menu = add(
        "a mod that needs the menu stays out and is named",
        "mods",
        offline,
        NET,
        &["AddViceNet"],
    );
    add(
        "a mod that needs the mods folder stays out",
        "mods",
        offline,
        &[],
        &["AddPandaMart", "Mods=Off"],
    );
    add(
        "only matching retired radio programs leave the game",
        "mods",
        offline,
        &[
            (
                "addons/AddSpotify/files/bin/mods/zSpotifyRadioTrial.dll",
                "managed",
            ),
            ("addons/AddSpotify/files/bin/mods/ViceHook.dll", "managed"),
            ("addons/AddSpotify/files/bin/mods/SpotifyRadio.ini", "mine"),
            ("bin/mods/zSpotifyRadioTrial.dll", "managed"),
            ("bin/mods/ViceHook.dll", "changed"),
            ("bin/mods/SpotifyRadio.ini", "mine"),
        ],
        &["AddAutoUpdate"],
    );
    add(
        "mods stay out of multiplayer without a word",
        "mods",
        offline,
        NET,
        &["AddViceNet", "Multiplayer"],
    );
    add(
        "a save's mod is taken out after a yes",
        "mods",
        offline,
        GARAGE,
        &[],
    );
    let no = add(
        "a save's mod stays and nothing starts after a no",
        "mods",
        offline,
        GARAGE,
        &["AddGarage", "Multiplayer"],
    );
    let closed = add(
        "a save's mod stays and nothing starts when the question is closed",
        "mods",
        offline,
        GARAGE,
        &["AddGarage", "Multiplayer"],
    );
    let benches = [
        ("1", "mods stay out of a benchmark"),
        ("custom", "mods stay out of an own benchmark"),
    ]
    .map(|(kind, name)| (kind, add(name, "mods", offline, NET, &["AddViceNet"])));
    // Each kind of settings file, as the mod has it and as the player changed it.
    const TEXTS: Files = &[
        ("addons/AddViceNet/files/bin/plugins/ViceNet.asi", "net"),
        ("addons/AddViceNet/files/bin/plugins/a.ini", "theirs"),
        ("addons/AddViceNet/files/bin/plugins/b.CFG", "theirs"),
        ("addons/AddViceNet/files/bin/plugins/c.json", "theirs"),
        ("addons/AddViceNet/files/bin/plugins/d.txt", "theirs"),
        ("addons/AddViceNet/files/bin/plugins/e.txt.asi", "theirs"),
        ("addons/AddViceNet/version.txt", "1.0"),
        ("bin/plugins/a.ini", "mine"),
        ("bin/plugins/b.CFG", "mine"),
        ("bin/plugins/c.json", "mine"),
        ("bin/plugins/d.txt", "mine"),
        ("bin/plugins/e.txt.asi", "mine"),
    ];
    add(
        "only the settings files that the player changed stay in the game",
        "mods",
        offline,
        TEXTS,
        &["AddViceNet"],
    );
    for (name, file) in [
        (
            "a player's folder in the place of a mod's file is left alone",
            "bin/plugins/ViceNet.asi/mine",
        ),
        (
            "a player's folder in the place of a mod's settings is left alone",
            "bin/plugins/net.ini/mine",
        ),
    ] {
        let files = Vec::leak([&NET[..5], &[(file, "mine")]].concat());
        add(name, "mods", offline, files, &["AddViceNet"]);
    }
    cases[no_menu].args["vise"] = json!(false);
    cases[no].answer = "No";
    cases[closed].answer = "Cancel";
    for (kind, case) in benches {
        cases[case].args["bench"] = json!(kind);
    }

    let mut add = |name, key: &str, pages: &Pages, files, on: &[&'static str]| {
        let mut case = Case::new(name, "update", pages, files);
        case.on = on.to_vec();
        case.args = json!({ "key": key });
        cases.push(case);
    };
    add(
        "the button installs a mod that is off",
        "AddGarage",
        &online,
        &[],
        &["ModMenu"],
    );
    add(
        "the button installs a mod that stays out for now",
        "AddGarage",
        &online,
        &[],
        &["AddGarage", "ModMenu=Off"],
    );
    add(
        "the button takes the newest of a pinned mod",
        "AddProne",
        &online,
        &[],
        &["AddProne", "Mods"],
    );
    add(
        "the button replaces a mod that is in the game",
        "AddViceNet",
        &online,
        NET,
        &["AddViceNet", "ModMenu"],
    );
    add(
        "the button names what kept a mod from being replaced",
        "AddViceNet",
        offline,
        NET,
        &["AddViceNet", "ModMenu"],
    );
    add(
        "the button says when there is no newer one",
        "AddGarage",
        &online,
        &[
            ("addons/AddGarage/files/x", ""),
            ("addons/AddGarage/version.txt", "v2\r\n"),
        ],
        &["AddGarage", "ModMenu"],
    );
}

pub fn orders(cases: &mut Vec<Case>, pages: &Pages) {
    let mut add = |name, files| cases.push(Case::new(name, "order", pages, files));
    add("order, nothing there", &[]);
    add(
        "order, the file first, then the folders",
        &[
            (
                "mods/order.ini",
                "# mine\r\n\r\n; x\n b.dll = OFF , a.dll, c.asi\r\nGone.dll=on\n",
            ),
            ("mods/a.dll", ""),
            ("mods/B.DLL", ""),
            ("mods/c.asi", ""),
            ("mods/readme.txt", ""),
            ("mods/sub/d.dll", ""),
            ("bin/mods/e.dll", ""),
            ("shared/mods/a.dll", ""),
        ],
    );
    add(
        "order, a host loads the plugins of its folder itself",
        &[
            ("mods/ViceHook.dll", ""),
            ("mods/c.asi", ""),
            ("bin/mods/d.asi", ""),
        ],
    );
    add(
        "order, a mod twice",
        &[("mods/order.ini", "a.dll=on\nA.DLL=off\n")],
    );
    add(
        "order, a line that is no rule",
        &[("mods/order.ini", "a.dll\n")],
    );
    add("order, a path", &[("mods/order.ini", "..\\a.dll=on\n")]);
    add(
        "order, neither on nor off",
        &[("mods/order.ini", "a.dll=yes\n")],
    );
    add("order, another ending", &[("mods/order.ini", "a.exe=on\n")]);
    add("order, a separator in a name", &[("mods/a,b.dll", "")]);
    // What Add Mod leaves: ordinary files for the PowerShell launcher, which does not know the record.
    add(
        "order, a mod that was added from a file",
        &[
            ("mods/order.ini", "Old.dll=off\r\n"),
            ("mods/Foo.dll", ""),
            ("mods/Foo.ini", ""),
            ("mods/Foo/data.bin", ""),
            ("mods/Foo/inner.dll", ""),
            (
                "addons/added-mods.json",
                r#"{"added":[{"mods":["Foo.dll"],"with":["Foo.ini","Foo/"]}]}"#,
            ),
        ],
    );
}

pub fn deletions(cases: &mut Vec<Case>, pages: &Pages) {
    let mut add = |name, key: &str, files| {
        let mut case = Case::new(name, "delete", pages, files);
        case.args = json!({ "key": key });
        cases.push(case);
        cases.len() - 1
    };
    const KEPT: Files = &[
        ("addons/AddViceNet/yours/bin/plugins/ViceNet.asi", "by hand"),
        ("preinstalled/AddViceNet.zip", "packed"),
        ("addons/AddProne/files/x", "another mod"),
    ];
    let net = &*Vec::leak([NET, KEPT].concat());
    add("delete, only what was installed goes", "AddViceNet", net);
    let no = add("delete, a no changes nothing", "AddViceNet", net);
    let closed = add("delete, a closed question is a no", "AddViceNet", net);
    let open = add("delete, not while the game runs", "AddViceNet", net);
    add("delete, what a save loses is named", "AddGarage", GARAGE);
    add("delete, nothing is installed", "AddGarage", net);
    add(
        "delete, a mod without some of its files",
        "AddViceNet",
        &NET[1..],
    );
    cases[no].answer = "No";
    cases[closed].answer = "Cancel";
    cases[open].args["game"] = json!(true);

    let mut add = |name, pick: usize, files| {
        let mut case = Case::new(name, "deleteFile", pages, files);
        case.args = json!({ "pick": pick });
        cases.push(case);
        cases.len() - 1
    };
    const FILES: Files = &[
        ("mods/order.ini", "b.asi=on"),
        ("mods/b.asi", "b"),
        ("mods/A.DLL", "a"),
        ("mods/ViceHook.dll", "host"),
        ("mods/readme.txt", ""),
        ("mods/c.dll.bak", ""),
        ("mods/sub/d.dll", ""),
        ("bin/mods/e.dll", "e"),
        ("bin/f.dll", ""),
        ("shared/mods/a.dll", "shared"),
    ];
    let first = add("delete a file, the first one", 0, FILES);
    add("delete a file, a file of another folder", 4, FILES);
    let no = add("delete a file, a no changes nothing", 1, FILES);
    let open = add("delete a file, not while the game runs", 1, FILES);
    add("delete a file, no mods", 0, &FILES[4..7]);
    add("delete a file, no folders", 0, &[]);
    cases[first].link = Some(("mods/link.dll", "bin/f.dll"));
    cases[no].answer = "No";
    cases[open].args["game"] = json!(true);
}
