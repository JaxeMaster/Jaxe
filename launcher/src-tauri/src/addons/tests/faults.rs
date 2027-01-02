use std::sync::atomic::Ordering;
use std::thread;

use serde_json::{Value, json};

use super::super::catalog::{self, Start};
use super::super::pins::{local, pins};
use super::super::turn::Turn;
use super::super::{action, agility, begin, kerosene, order, refresh, set_up, sixm, vise_files};
use super::*;
use crate::actions::Refusal;
use crate::testing::{self, hold};
use crate::ui::{Script, Stop};

const WHOLE_VISE: Files = &[
    ("vise/xinput1_4.dll", "proxy"),
    ("vise/vise_core.dll", "core"),
    ("vise/plugins/vise-menu.asi", "menu"),
    ("vise/version.txt", "v0.9.0"),
];

fn set_vise(base: &Base, on: bool) -> bool {
    vise_files::set(base, &Script::default(), on).unwrap()
}

/// A network where every download goes on until it is told to stop.
struct Endless(Pages);

impl Web for Endless {
    fn text(&self, url: &str, seconds: u64) -> io::Result<String> {
        self.0.text(url, seconds)
    }

    fn redirect(&self, url: &str, seconds: u64) -> io::Result<String> {
        self.0.redirect(url, seconds)
    }

    fn file(&self, ui: &dyn Ui, _: Download, to: &Path, _: u64) -> Done {
        fs::write(to, "half")?;
        loop {
            ui.check()?;
            thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn giving_up_a_download_changes_nothing_and_starts_nothing() {
    let place = Place::new("cancel");
    let root = place.root();
    tree(&root, WHOLE_VISE);
    // Held back, so that the good one is fetched.
    tree(&root, &[("vise/version.txt", &pins().vise.held_back[0])]);
    tree(
        &root,
        &[("mods/Kerosene.asi", "x"), ("kerosene/mods/a", "x")],
    );
    let base = Base::testing(&root, Arc::new(Endless(place.pages.clone())));
    let before = content(&root);
    let ui = Script::default();
    for on in [
        ["ModMenu", "Mods"],
        ["Kerosene", "Mods"],
        ["AddProne", "Mods"],
    ] {
        ui.stop.store(false, Ordering::Relaxed);
        let result = thread::scope(|threads| {
            threads.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                ui.stop.store(true, Ordering::Relaxed);
            });
            // Kerosene is only taken out by a start without it.
            match on[0] {
                "Kerosene" => kerosene::set(&base, &ui, true).map(drop),
                "ModMenu" => vise_files::set(&base, &ui, true).map(drop),
                _ => set_up(&base, &ui, &settings(&on), false).map(drop),
            }
        });
        assert_eq!(result, Err(Stop::Cancelled), "{on:?}");
        assert!(!base.session().vise_checked);
        if on[0] != "AddProne" {
            assert_eq!(content(&root), before, "{on:?}");
        }
    }
    assert!(!root.join("mods").join("prone-firing.asi").exists());
    assert_eq!(content(&root.join("vise")).len(), WHOLE_VISE.len());
}

#[test]
fn a_vise_that_is_in_use_stays_whole_and_in_the_game() {
    let mut place = Place::new("in-use");
    let v = &pins().vise;
    let bundle: Vec<_> = WHOLE_VISE[..3]
        .iter()
        .map(|(path, _)| (path.strip_prefix("vise/").unwrap(), "new"))
        .collect();
    place.pages.zip("vise.zip", &bundle);
    place.pages.pinned(&v.instead, "vise.zip");
    let root = place.root();
    tree(&root, WHOLE_VISE);
    tree(
        &root,
        &[("vise/version.txt", &v.held_back[0]), ("vise.old/x/y", "")],
    );
    tree(
        &root,
        &[
            ("bin/xinput1_4.dll", "proxy"),
            ("bin/vise_core.dll", "core"),
        ],
    );
    let held = hold(&root.join("vise.old").join("x"));
    let base = place.base();
    assert!(set_vise(&base, true));
    drop(held);
    assert!(
        base.session()
            .vise_note
            .contains("the new copy was not used")
    );
    let files = content(&root);
    assert_eq!(files["vise/version.txt"], v.held_back[0]);
    assert_eq!(files["vise/vise_core.dll"], "core");
    assert_eq!(files["bin/xinput1_4.dll"], "proxy");
    assert!(!files.keys().any(|name| name.starts_with("vise.new")));
}

#[test]
fn a_players_file_with_the_name_of_a_sample_is_kept_out_of_the_way() {
    // The PowerShell launcher deletes these two by their names.
    let place = Place::new("samples");
    let root = place.root();
    tree(&root, WHOLE_VISE);
    tree(
        &root,
        &[
            ("vise/scripts/vise_trainer.luau", "theirs"),
            ("bin/scripts/vise_trainer.luau", "theirs"),
            ("bin/scripts/reminder.luau", "mine"),
        ],
    );
    assert!(set_vise(&place.base(), true));
    let files = content(&root.join("bin"));
    assert!(!files.keys().any(|name| name.starts_with("scripts/")));
    assert_eq!(files["yours/scripts/reminder.luau"], "mine");
    assert!(!files.contains_key("yours/scripts/vise_trainer.luau"));
}

#[test]
fn switching_kerosene_channels_keeps_the_players_settings_and_matches_the_host() {
    let place = Place::new("two-kerosene-channels");
    let root = place.root();
    tree(
        &root,
        &[
            ("kerosene/mods/ViceHook.dll", "managed-host"),
            ("kerosene/mods/Kerosene.asi", "menu 2"),
            ("kerosene/mods/Kerosene/a", "managed data"),
            ("kerosene/version.txt", &pins().kerosene.tag),
            ("kerosene-patched/Kerosene.asi", "rebuilt"),
            ("kerosene.upstream/mods/ViceHook.dll", "new-host"),
            ("kerosene.upstream/mods/Kerosene.asi", "new-menu"),
            ("kerosene.upstream/mods/Kerosene/a", "new data"),
            ("kerosene.upstream/version.txt", "v0.16.0"),
            ("kerosene.upstream/checked.txt", "v0.16.0"),
            ("mods/Kerosene/settings.ini", "mine"),
        ],
    );
    let base = place.base();
    for (upstream, host, menu) in [
        (false, "managed-host", "rebuilt"),
        (true, "new-host", "new-menu"),
        (false, "managed-host", "rebuilt"),
    ] {
        assert!(kerosene::set_channel(&base, &Script::default(), true, upstream).unwrap());
        assert_eq!(
            fs::read_to_string(root.join("mods/ViceHook.dll")).unwrap(),
            host
        );
        assert_eq!(
            fs::read_to_string(root.join("mods/Kerosene.asi")).unwrap(),
            menu
        );
        assert_eq!(
            fs::read_to_string(root.join("mods/Kerosene/settings.ini")).unwrap(),
            "mine"
        );
        assert!(!root.join("mods/yours/ViceHook.dll").exists());
    }
}

#[test]
fn another_mods_host_is_kept_out_of_the_way_of_kerosene() {
    // The PowerShell launcher deletes or replaces it by its name.
    let place = Place::new("host");
    let root = place.root();
    let host = root.join("mods").join("ViceHook.dll");
    tree(
        &root,
        &[
            ("kerosene/mods/ViceHook.dll", "theirs"),
            ("kerosene/mods/Kerosene.asi", "menu"),
            ("kerosene/mods/Kerosene/a", ""),
            ("kerosene/version.txt", &pins().kerosene.tag),
            ("mods/ViceHook.dll", "mine"),
        ],
    );
    let base = place.base();
    let set = |on| kerosene::set(&base, &Script::default(), on).unwrap();
    assert!(set(true));
    assert_eq!(fs::read_to_string(&host).unwrap(), "theirs");
    assert!(!set(false));
    assert!(!host.exists());
    fs::write(&host, "mine 2").unwrap();
    assert!(!set(false));
    let kept = content(&root.join("mods").join("yours"));
    let kept: Vec<_> = kept.iter().map(|(name, text)| (&**name, &**text)).collect();
    assert_eq!(
        kept,
        [("ViceHook.dll", "mine"), ("ViceHook.dll.2", "mine 2")]
    );
}

#[test]
fn the_players_vise_settings_keep_every_byte() {
    let place = Place::new("vise-ini");
    let root = place.root();
    tree(&root, WHOLE_VISE);
    let base = place.base();
    let ini = root.join("bin").join("vise.ini");
    let added = "\r\nmax_scripts = 64\r\nenable_luau_watch = true\r\nenable_overlay = true\r\n";
    let add = |text: &[u8]| [text, added.as_bytes()].concat();
    let long = added.trim_start();
    for (old, new) in [
        // The section at the very end, in another case, behind a mark, with letters of an old encoding.
        (
            b"\xef\xbb\xbfname = M\xfcller\n[VISE]".to_vec(),
            add(b"name = M\xfcller\n[VISE]"),
        ),
        (
            b"[vise]\nx = 1\n".to_vec(),
            [b"[vise]\n", long.as_bytes(), b"x = 1\n"].concat(),
        ),
        // UTF-16 is left alone.
        (b"\xff\xfe[\0v\0".to_vec(), b"\xff\xfe[\0v\0".to_vec()),
    ] {
        write_whole(&ini, &old).unwrap();
        assert!(set_vise(&base, true));
        assert_eq!(fs::read(&ini).unwrap(), new);
        assert!(set_vise(&base, true));
        assert_eq!(fs::read(&ini).unwrap(), new, "changed again");
    }
}

#[test]
fn multiplayer_without_any_checksum_is_not_used() {
    // The PowerShell launcher takes such a file as it is.
    let mut place = Place::new("no-sum");
    let repo = &pins().sixm.repo;
    let link = |file: &str| format!("https://github.com/{repo}/releases/download/v2026.1/{file}");
    let assets: Vec<_> = ["sixm.dll", "sixm_host.dll"]
        .iter()
        .map(|file| json!({ "name": file, "browser_download_url": link(file) }))
        .collect();
    let list = json!([{ "tag_name": "v2026.1", "assets": assets }]).to_string();
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=40");
    place.pages.says(&url, list);
    let (base, ui) = (place.base(), Script::default());
    assert!(!sixm::set(&base, &ui, true).unwrap());
    sixm::update(&base, &ui, true).unwrap();
    let said = "Multiplayer (FasterMP) could not be downloaded (sixm_host.dll does not match its checksum). Try again later.";
    assert_eq!(ui.told(), [said]);
    assert!(content(&place.root()).is_empty());
}

/// The catalogue's ViceNet in version 1.0, in the game.
pub fn mod_in_game(root: &Path) {
    tree(
        root,
        &[
            ("addons/AddViceNet/files/bin/plugins/ViceNet.asi", "net 1"),
            ("addons/AddViceNet/version.txt", "1.0"),
            ("bin/plugins/ViceNet.asi", "net 1"),
        ],
    );
}

pub fn offer_mod(place: &mut Place, files: Files) {
    let m = catalog::find("AddViceNet").unwrap();
    place.pages.zip("ViceNet-2.0-vise.zip", files);
    let release = place
        .pages
        .release(&m.repo, "2.0", &["ViceNet-2.0-vise.zip"], None);
    let url = format!(
        "https://api.github.com/repos/{}/releases?per_page=10",
        m.repo
    );
    place.pages.says(&url, format!("[{release}]"));
}

pub fn update_mod(base: &Base) -> Vec<String> {
    let ui = Script::default();
    let m = catalog::find("AddViceNet").unwrap();
    let on = settings(&["AddViceNet", "ModMenu", "Mods"]);
    let done = catalog::update(base, &ui, m, &on).unwrap();
    [ui.told(), done.iter().map(text::Text::english).collect()].concat()
}

#[test]
fn a_mod_that_would_write_outside_its_folders_changes_nothing() {
    for entry in [
        "V/bin/plugins/../../../../evil.exe",
        "V/bin/plugins/vise-menu.asi",
        "V/bin/plugins/a//b",
    ] {
        let mut place = Place::new("evil");
        mod_in_game(&place.root());
        offer_mod(
            &mut place,
            &[("V/bin/plugins/ViceNet.asi", "net 2"), (entry, "evil")],
        );
        let before = content(place.dir.path());
        let said = format!("ViceNet could not be updated: unexpected file {entry}.");
        assert_eq!(update_mod(&place.base()), [said]);
        assert_eq!(content(place.dir.path()), before);
    }
}

#[test]
fn a_mod_whose_files_are_in_use_stays_in_its_version() {
    let mut place = Place::new("mod-in-use");
    mod_in_game(&place.root());
    offer_mod(&mut place, &[("V/bin/plugins/ViceNet.asi", "net 2")]);
    let plugins = place.root().join("bin").join("plugins");
    let before = content(&place.root());
    let held = hold(&plugins);
    let said = update_mod(&place.base());
    drop(held);
    assert_eq!(
        said,
        ["ViceNet could not be updated: its old files are in use."]
    );
    assert_eq!(content(&place.root()), before);

    // The old files are out, but the new ones cannot take their place: the old ones come back.
    let old = place.root().join("addons/AddViceNet/files.old/x");
    write_whole(&old.join("y"), b"").unwrap();
    let before = content(&place.root());
    let held = hold(&old);
    let said = update_mod(&place.base());
    drop(held);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(content(&place.root()), before);
}

#[test]
fn a_mod_whose_update_was_cut_off_is_back_without_a_network() {
    let place = Place::new("cut-off");
    let root = place.root();
    mod_in_game(&root);
    let whole = content(&root);
    fs::remove_file(root.join("bin/plugins/ViceNet.asi")).unwrap();
    let files = root.join("addons/AddViceNet/files");
    fs::rename(&files, files.with_extension("old")).unwrap();
    let s = settings(&["AddViceNet", "ModMenu", "Mods"]);
    let start = Start {
        settings: &s,
        bench: false,
        vise_in: true,
    };
    let ui = Script::default();
    catalog::set_all(&place.base(), &ui, start).unwrap();
    assert!(ui.told().is_empty());
    assert_eq!(content(&root), whole);
}

#[test]
fn a_large_file_of_a_mod_is_put_in_and_taken_out_like_a_small_one() {
    let place = Place::new("large");
    let root = place.root();
    let large = "x".repeat((1 << 20) + 1);
    tree(
        &root,
        &[("addons/AddViceNet/files/bin/plugins/large.asi", &large)],
    );
    tree(&root, &[("bin/plugins/large.asi", "by hand")]);
    let (base, m) = (place.base(), catalog::find("AddViceNet").unwrap());
    let live = root.join("bin").join("plugins").join("large.asi");
    let turn = Turn::take(&base).unwrap();
    assert!(catalog::set(&base, &turn, m, true));
    assert_eq!(fs::metadata(&live).unwrap().len(), large.len() as u64);
    assert!(catalog::set(&base, &turn, m, false) && !live.exists());
    let files = content(&root.join("addons").join("AddViceNet"));
    assert_eq!(files["yours/bin/plugins/large.asi"], "by hand");
    assert_eq!(files["files/bin/plugins/large.asi"], large);
}

#[test]
fn a_benchmark_has_no_community_mods() {
    let place = Place::new("bench");
    mod_in_game(&place.root());
    let s = settings(&["AddViceNet", "ModMenu", "Mods"]);
    let start = Start {
        settings: &s,
        bench: true,
        vise_in: true,
    };
    catalog::set_all(&place.base(), &Script::default(), start).unwrap();
    assert!(content(&place.root().join("bin")).is_empty());
}

/// As much of a DLL as is looked at: the text of its version.
fn dll(version: &str) -> String {
    let wide = |text: &str| {
        text.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    };
    let value = version.len() as u16 + 1;
    let mut bytes = b"MZ filler FileVersion ".to_vec();
    bytes.extend(
        [32 + value * 2, value, 1]
            .iter()
            .flat_map(|n| n.to_le_bytes()),
    );
    bytes.extend(wide(&format!("FileVersion\0\0{version}\0")));
    String::from_utf8(bytes).unwrap()
}

#[test]
fn directx_files_are_replaced_together_by_exactly_the_right_version() {
    let pin = &pins().agility;
    let (right, other) = (dll(&format!("{}.0", pin.version)), dll("1.6.0.0"));
    let zip = |place: &mut Place, layers: &str| {
        let folder = "build/native/bin/x64/";
        let names = ["D3D12Core.dll", "d3d12SDKLayers.dll"].map(|n| format!("{folder}{n}"));
        place
            .pages
            .zip("sdk.zip", &[(&names[0], &right), (&names[1], layers)]);
        place.pages.pinned(&pin.file, "sdk.zip");
    };
    let mut place = Place::new("sdk");
    let to = local(r"bin\D3D12");
    let files: Files = &[
        ("bin/D3D12/D3D12Core.dll", &other),
        ("bin/D3D12/d3d12SDKLayers.dll", &right),
    ];
    tree(&place.root(), files);
    let get = |place: &Place| agility::get(&place.base(), &Script::default(), false).unwrap();

    assert!(!get(&place), "offline");
    zip(&mut place, &other);
    assert!(!get(&place), "another version in the download");
    assert_eq!(content(&place.root().join(&to))["D3D12Core.dll"], other);
    zip(&mut place, &right);
    assert!(get(&place));
    assert_eq!(content(&place.root().join(&to))["D3D12Core.dll"], right);
    place.pages.all.clear();
    assert!(get(&place), "right files are not fetched again");
}

#[test]
fn a_start_without_a_network_says_what_is_missing_and_goes_on() {
    let place = Place::new("offline");
    let ui = Script::default();
    let on = settings(&["ModMenu", "Kerosene", "Mods", "AddViceNet", "AddProne"]);
    let prepared = set_up(&place.base(), &ui, &on, false).unwrap();
    assert!(prepared.vise_wanted && !prepared.menus.vise && !prepared.menus.kerosene);
    let version = &pins().agility.version;
    assert_eq!(
        ui.told(),
        [
            "The mod menu (VISE) could not be used: it could not be downloaded (offline).\nThe game starts without it.",
            "Kerosene could not be installed or activated. Close the game and retry Tools > Update Kerosene.",
            "These mods are not in this start:\nViceNet: it needs Mod menu (VISE) on.",
            &format!(
                r"bin\D3D12 is not the DirectX 12 Agility SDK {version} this build runs with. The game may not start. Check your connection and folder permissions, then retry Tools > Update DirectX."
            ),
        ]
    );

    // Multiplayer: without the rebuilt core both menus stay out.
    let ui = Script::default();
    let prepared = set_up(
        &place.base(),
        &ui,
        &settings(&["ModMenu", "Kerosene", "Multiplayer", "Mods=Off"]),
        false,
    )
    .unwrap();
    assert!(!prepared.vise_wanted);
    let told = ui.told();
    assert!(
        told[0]
            .starts_with("VISE was skipped because the multiplayer compatibility file is missing."),
        "{told:?}"
    );
    assert!(
        told[1].starts_with("To use multiplayer, turn on Mods"),
        "{told:?}"
    );
    assert_eq!(told.len(), 3, "{told:?}");
}

#[test]
fn the_order_of_mods_is_saved_by_their_places_in_the_list() {
    let place = Place::new("order");
    let root = place.root();
    tree(
        &root,
        &[
            ("mods/a.dll", ""),
            ("mods/b.asi", ""),
            ("mods/order.ini", "b.asi=on"),
        ],
    );
    let base = place.base();
    let save = |picks: Value| order::save(&base, &serde_json::from_value::<Vec<_>>(picks).unwrap());
    let pick = |id: usize, on: bool, needs: &str| json!({ "id": id, "on": on, "needs": needs });
    assert_eq!(
        save(json!([pick(0, true, "")])),
        Err(Refusal::Unknown),
        "nothing was listed"
    );
    let names: Vec<_> = order::list(&base)
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(names, ["b.asi", "a.dll"]);
    save(json!([
        pick(1, false, " "),
        pick(0, true, " a.dll, c.dll ")
    ]))
    .unwrap();
    let file = root.join("mods").join("order.ini");
    let saved = "a.dll=off\r\nb.asi=on,a.dll, c.dll";
    assert_eq!(fs::read_to_string(&file).unwrap(), saved);
    for bad in [
        json!([]),
        json!([pick(0, true, "")]),
        json!([pick(0, true, ""), pick(0, true, "")]),
        json!([pick(0, true, ""), pick(2, true, "")]),
        json!([pick(0, true, "x\r\nevil.dll=on"), pick(1, true, "")]),
        json!([pick(0, true, &"x".repeat(3000)), pick(1, true, "")]),
    ] {
        assert_eq!(save(bad.clone()), Err(Refusal::Unknown), "{bad}");
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), saved);
    assert_eq!(order::list(&base).unwrap()[1].needs, "a.dll, c.dll");
}

#[test]
fn the_window_can_only_name_mods_of_the_catalogue() {
    let test = testing::ctx("addons-actions");
    for key in ["", "ModMenu", "addviceNet", "../AddViceNet"] {
        for name in ["update", "delete"] {
            let result = action(&test.ctx, name, json!({ "key": key }));
            assert_eq!(result, Err(Refusal::Unknown), "{name} {key}");
        }
    }
    assert_eq!(
        action(&test.ctx, "update", json!("AddViceNet")),
        Err(Refusal::Unknown)
    );
    // Every one of them has its switch in the window.
    for m in &pins().mods {
        assert_eq!(
            crate::schema::schema().choices(&m.key),
            ["Off", "On"],
            "{}",
            m.key
        );
    }
}

#[test]
fn the_window_hears_of_versions_reasons_and_the_menu_key() {
    let test = testing::ctx("addons-facts");
    let root = test.install.root.clone();
    mod_in_game(&root);
    let menu = r#"{"ui":{"toggle_vk":116,"scale":1}}"#;
    tree(&root, &[("bin/plugins/vise-menu-settings.json", menu)]);
    test.file("jaxe/jaxe.ini", "AddViceNet=On\r\nModMenu=Off\r\n");
    test.store.load();
    refresh(&test.ctx);
    let fact = test.facts()["addons"].clone();
    assert_eq!(fact["menuKey"], "F5");
    let mods = fact["mods"].as_array().unwrap();
    let keys: Vec<_> = mods.iter().map(|m| m["key"].as_str().unwrap()).collect();
    assert_eq!(
        keys,
        pins().mods.iter().map(|m| &*m.key).collect::<Vec<_>>()
    );
    assert!(!keys.contains(&"AddSpotify"));
    let net = json!({ "key": "AddViceNet", "version": "1.0", "there": true, "out": { "key": "addons.out.vise", "args": [] } });
    assert_eq!(mods.last(), Some(&net));
    assert_eq!(
        mods.iter().find(|m| m["key"] == "AddEmotes").unwrap(),
        &json!({ "key": "AddEmotes", "version": "", "there": false, "out": null })
    );
    // Asked right after the switch was turned, without waiting for the fact.
    test.store
        .save(&[("ModMenu".to_owned(), "On".to_owned())].into(), |_| false)
        .unwrap();
    let now = action(&test.ctx, "mod", json!({ "key": "AddViceNet" })).unwrap();
    assert_eq!(now["out"], Value::Null);
}

#[test]
fn opening_the_launcher_takes_away_what_only_older_versions_used() {
    let test = testing::ctx("addons-begin");
    let root = test.install.root.clone();
    let files: Files = &[
        ("menyoo/Menyoo.asi", "x"),
        ("mods/mine.asi", "x"),
        ("bin/scripts/mine.luau", "x"),
        ("bin/scripts/SprintEverywhere.luau", "x"),
    ];
    tree(&root, files);
    begin(&test.ctx);
    let left: Vec<_> = content(&root).into_keys().collect();
    let mine = [
        "bin/scripts/mine.luau",
        "jaxe.ini",
        "jaxe.ps1",
        "mods/mine.asi",
    ];
    assert_eq!(left, mine);
}

#[test]
fn the_bundled_prone_zip_needs_its_own_checksum() {
    // The installer keeps a static catalogue entry while its download worker runs.
    static PRONE: std::sync::OnceLock<super::super::pins::Mod> = std::sync::OnceLock::new();
    let place = Place::new("prone");
    let base = place.base();
    let pages = Pages {
        dir: base.root.join("preinstalled"),
        ..Pages::default()
    };
    let zip = "AddProne.zip";
    let good = &[("prone-firing.asi", "plugin")];
    let packed = pages.zip(zip, good);
    let original = fs::read(pages.dir.join(zip)).unwrap();
    let m = PRONE.get_or_init(|| {
        let all: super::super::pins::Pins =
            serde_json::from_str(include_str!("../../../../schema/addons.json")).unwrap();
        let mut m = all.mods.into_iter().find(|m| m.key == "AddProne").unwrap();
        let pin = m.pin.as_mut().unwrap();
        pin.packed = packed;
        m
    });
    let ui = Script::default();
    pages.zip(zip, &[("prone-firing.asi", "other")]);
    let failure = catalog::install(&base, &ui, m, true).unwrap().unwrap_err();
    assert_eq!(failure.key, "addons.why.checksum");
    assert!(!catalog::is_there(&base, m));

    fs::write(pages.dir.join(zip), original).unwrap();
    #[cfg(windows)]
    testing::marker::mark(&pages.dir.join(zip));
    catalog::install(&base, &ui, m, true).unwrap().unwrap();
    assert_eq!(catalog::version(&base, m), m.pin.as_ref().unwrap().tag);
    let files = content(&catalog::dir(&base, m).join("files/mods"));
    assert_eq!(files["prone-firing.asi"], "plugin");
    #[cfg(windows)]
    testing::marker::check(&catalog::dir(&base, m).join("files/mods/prone-firing.asi"));
}

#[cfg(windows)]
#[test]
fn windows_blocks_pause_only_automatic_downloads_until_a_verified_install() {
    struct Blocked(Pages, i32);
    impl Web for Blocked {
        fn text(&self, url: &str, seconds: u64) -> io::Result<String> {
            self.0.text(url, seconds)
        }
        fn redirect(&self, url: &str, seconds: u64) -> io::Result<String> {
            self.0.redirect(url, seconds)
        }
        fn file(&self, _: &dyn Ui, _: Download, _: &Path, _: u64) -> Done {
            Err(io::Error::from_raw_os_error(self.1).into())
        }
    }
    for (code, existing) in [(225, false), (226, true), (5, false)] {
        let mut place = Place::new("paused");
        let root = place.root();
        if existing {
            mod_in_game(&root);
        }
        offer_mod(&mut place, &[("V/bin/plugins/ViceNet.asi", "net 2")]);
        let base = Base::testing(&root, Arc::new(Blocked(place.pages.clone(), code)));
        let s = settings(&["AddViceNet", "Mods", "ModMenu", "AddAutoUpdate"]);
        let play = |base: &Base| {
            let ui = Script::default();
            catalog::set_all(
                base,
                &ui,
                Start {
                    settings: &s,
                    bench: false,
                    vise_in: true,
                },
            )
            .unwrap();
            ui.told()
        };
        let marker = root.join("addons/AddViceNet/jaxe-blocked-download.txt");
        let live = root.join("bin/plugins/ViceNet.asi");
        let said = play(&base);
        if code == 5 {
            assert!(!marker.exists());
            assert!(!said.is_empty());
            play(&place.base());
            assert_eq!(fs::read(live).unwrap(), b"net 2");
            continue;
        }
        assert_eq!(said.len(), 1);
        assert!(
            said[0].contains("Windows blocked ViceNet (ViceNet-2.0-vise.zip)"),
            "{said:?}"
        );
        assert_eq!(fs::read_to_string(&marker).unwrap(), "ViceNet-2.0-vise.zip");
        assert!(play(&base).is_empty());
        assert!(play(&place.base()).is_empty());
        if existing {
            assert_eq!(fs::read(&live).unwrap(), b"net 1");
        } else {
            assert!(!live.exists());
        }
        assert!(update_mod(&base)[0].contains("Windows blocked"));
        assert!(marker.exists());
        assert!(update_mod(&place.base())[0].contains("installed"));
        assert!(!marker.exists());
        play(&place.base());
        assert_eq!(fs::read(live).unwrap(), b"net 2");
    }
}

#[test]
fn retired_radio_is_not_offered_even_with_a_saved_switch() {
    let test = testing::ctx("retired-actions");
    let s = Settings::read(&crate::ini::Document::parse(
        "AddSpotify=On\nAddAutoUpdate=On",
    ));
    assert!(s.on("AddAutoUpdate") && s.on("AddProne"));
    assert!(!s.on("AddSpotify"));
    assert!(catalog::find("AddSpotify").is_none());
    for name in ["mod", "update", "delete"] {
        assert_eq!(
            action(&test.ctx, name, json!({"key": "AddSpotify"})),
            Err(Refusal::Unknown)
        );
    }
    assert!(action(&test.ctx, "mod", json!({"key": "AddProne"})).is_ok());
}

#[test]
fn retired_radio_cleanup_at_play_and_benchmark_keeps_manual_files() {
    let place = Place::new("retired");
    let base = place.base();
    let cache = base.root.join("addons/AddSpotify");
    let saved = cache.join("files/bin/mods");
    let live = base.bin().join("mods");
    let programs = [
        "zSpotifyRadioTrial.dll",
        "SpotifySpatialAudio.exe",
        "SpotifyRadioMetadata.exe",
        "RadioControlPanel.exe",
        "ViceHook.dll",
    ];
    tree(
        &cache,
        &[
            ("version.txt", "old"),
            ("yours/bin/mods/ViceHook.dll", "backup"),
        ],
    );
    let s = settings(&["AddSpotify", "AddAutoUpdate"]);
    tree(&live, &[("ViceHook.dll", "no cache")]);
    set_up(&base, &Script::default(), &s, false).unwrap();
    assert_eq!(content(&live)["ViceHook.dll"], "no cache");
    for bench in [false, true] {
        for name in programs {
            tree(&saved, &[(name, "managed")]);
            tree(&live, &[(name, "managed")]);
        }
        let keep = &[("SpotifyRadio.ini", "mine"), ("unrelated.dll", "other")];
        tree(&saved, keep);
        tree(&live, keep);
        let before = content(&cache);
        let prepare = || set_up(&base, &Script::default(), &s, bench).unwrap();
        assert!(prepare().deployed_mods.is_empty());
        assert_eq!(content(&live).len(), 2);
        for (name, value) in keep {
            assert_eq!(content(&live)[*name], *value);
        }
        assert_eq!(content(&cache), before);

        for name in ["ViceHook.dll", "RadioControlPanel.exe"] {
            tree(&live, &[(name, "changed")]);
            let time = fs::metadata(saved.join(name)).unwrap().modified().unwrap();
            File::options()
                .write(true)
                .open(live.join(name))
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
        prepare();
        assert_eq!(content(&live)["ViceHook.dll"], "changed");
        assert_eq!(content(&live)["RadioControlPanel.exe"], "changed");
        assert_eq!(content(&cache), before);
    }
}

#[cfg(windows)]
#[test]
fn retired_radio_lock_warns_and_stops_launch_until_retry() {
    let test = testing::ctx("retired-lock");
    let root = &test.install.root;
    let live = root.join("bin/mods");
    let right = dll(&format!("{}.0", pins().agility.version));
    tree(
        root,
        &[
            ("bin/D3D12/D3D12Core.dll", &right),
            ("bin/D3D12/d3d12SDKLayers.dll", &right),
        ],
    );
    let file = "zSpotifyRadioTrial.dll";
    let s = settings(&[]);
    for bench in [false, true] {
        for deny_read in [true, false] {
            let ui = Script::default();
            let files = &[(file, "managed")];
            tree(&root.join("addons/AddSpotify/files/bin/mods"), files);
            tree(&live, files);
            let lock = if deny_read {
                testing::unreadable(&live.join(file))
            } else {
                hold(&live)
            };
            let prepare = || super::super::prepare_run(&test.ctx, &ui, &s, bench);
            assert_eq!(prepare(), Err(Stop::Cancelled));
            assert!(ui.told().iter().any(|line| line.contains("Spotify Radio")));
            drop(lock);
            assert!(live.join(file).is_file());
            prepare().unwrap();
            assert!(!live.join(file).exists());
        }
    }
}
