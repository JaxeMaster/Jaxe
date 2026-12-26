use super::super::{catalog, mod_files::Map};
use super::*;
use crate::ui::Script;

const PHONE: Files = &[
    ("plugins/phonemod.asi", "phone"),
    ("plugins/pandamart.ini", "defaults"),
    ("plugins/catalog/entry.json", "item"),
];

#[test]
fn pandamart_maps_plugins_and_legacy_mods() {
    let map = Map::new(&catalog::find("AddPandaMart").unwrap().map).unwrap();
    let paths = PHONE
        .iter()
        .map(|(name, _)| *name)
        .chain(["mods/legacy.asi"]);
    let placed: Vec<_> = paths.map(|name| map.place(name).unwrap()).collect();
    assert_eq!(
        placed,
        [
            "bin/plugins/phonemod.asi",
            "bin/plugins/pandamart.ini",
            "bin/plugins/catalog/entry.json",
            "mods/legacy.asi",
        ]
        .map(|path| Some(PathBuf::from(path)))
    );
    assert_eq!(map.place("plugins/other.asi").unwrap(), None);
}

fn offer(place: &mut Place, key: &str, tag: &str, name: &str, files: Files) {
    let m = catalog::find(key).unwrap();
    place.pages.zip(name, files);
    let release = place.pages.release(&m.repo, tag, &[name], None);
    let url = format!(
        "https://api.github.com/repos/{}/releases?per_page=10",
        m.repo
    );
    place.pages.says(&url, format!("[{release}]"));
}

fn update(base: &Base, key: &str) -> Result<String, Vec<String>> {
    let ui = Script::default();
    let m = catalog::find(key).unwrap();
    let on = settings(&[key, "ModMenu", "Mods"]);
    let done = catalog::update(base, &ui, m, &on).unwrap();
    done.map(|msg| msg.english()).ok_or_else(|| ui.told())
}

#[test]
fn pandamart_installs_a_plugin_only_zip() {
    let mut place = Place::new("plugins");
    offer(&mut place, "AddPandaMart", "v8", "PandaMart-v8.zip", PHONE);
    update(&place.base(), "AddPandaMart").unwrap();
    let files = content(&place.root().join("addons/AddPandaMart/files"));
    assert_eq!(files.len(), PHONE.len());
    for (name, data) in PHONE {
        assert_eq!(files[&format!("bin/{name}")], *data);
    }
}

#[test]
fn pandamart_installs_a_legacy_mods_only_zip() {
    let mut place = Place::new("legacy");
    offer(
        &mut place,
        "AddPandaMart",
        "v7",
        "PandaMart-v7.zip",
        &[("mods/legacy.asi", "old")],
    );
    update(&place.base(), "AddPandaMart").unwrap();
    let files = content(&place.root().join("addons/AddPandaMart/files"));
    assert_eq!(files["mods/legacy.asi"], "old");
}

#[test]
fn pandamart_rejects_a_zip_without_installable_files() {
    let mut place = Place::new("unmapped");
    offer(
        &mut place,
        "AddPandaMart",
        "v8",
        "PandaMart-v8.zip",
        &[("plugins/unrelated.asi", "other")],
    );
    let failure = update(&place.base(), "AddPandaMart").unwrap_err();
    assert_eq!(
        failure,
        [
            "PandaMart could not be installed: the mod is packed differently now: it needs a Jaxe update."
        ]
    );
    assert!(!place.root().join("addons/AddPandaMart/files").exists());
}

#[test]
fn incomplete_or_mixed_plugins_leave_the_working_release_in_place() {
    for files in [
        &PHONE[..1],
        &PHONE[1..],
        &PHONE[..2],
        &[PHONE, &[("mods/a.dll", "legacy")]].concat(),
    ] {
        let mut place = Place::new("partial");
        tree(
            &place.root(),
            &[
                ("addons/AddPandaMart/files/mods/legacy.asi", "old"),
                ("addons/AddPandaMart/version.txt", "v7"),
                ("mods/legacy.asi", "old"),
            ],
        );
        let before = content(&place.root());
        offer(&mut place, "AddPandaMart", "v8", "PandaMart-v8.zip", files);
        assert!(update(&place.base(), "AddPandaMart").unwrap_err()[0].contains("complete"));
        assert_eq!(content(&place.root()), before);
    }
}

fn bundle(place: &Place, version: &str) {
    tree(
        &place.root(),
        &[
            ("vise/xinput1_4.dll", "proxy"),
            ("vise/vise_core.dll", "core"),
            ("vise/plugins/vise-menu.asi", "menu"),
            ("vise/version.txt", "v9.9.9"),
            (
                "vise/vise-bundle.json",
                &format!(r#"{{"version":"{version}"}}"#),
            ),
        ],
    );
}

fn play(base: &Base, on: &[&str]) -> Vec<String> {
    let ui = Script::default();
    super::super::set_up(base, &ui, &settings(on), false).unwrap();
    ui.told()
}

#[test]
fn pandamart_checks_the_deployed_bundle_and_migrates_only_missing_settings() {
    let mut place = Place::new("phone");
    offer(&mut place, "AddPandaMart", "v8", "PandaMart-v8.zip", PHONE);
    let base = place.base();
    update(&base, "AddPandaMart").unwrap();
    tree(
        &place.root(),
        &[
            ("mods/pandamart.ini", "player"),
            ("mods/phonemod.ini", "old"),
            ("bin/plugins/phonemod.ini", "new"),
        ],
    );
    let plugin = base.bin().join("plugins/phonemod.asi");
    let on = &["AddPandaMart", "ModMenu", "Mods=Off"];
    for version in ["0.9.7", "0.9.10-pre", "", "0.9.8", "0.9.10"] {
        bundle(&place, version);
        let said = play(&base, on);
        let works = matches!(version, "0.9.8" | "0.9.10");
        assert_eq!(plugin.is_file(), works, "{version}: {said:?}");
        assert_eq!(said.join(" ").contains("0.9.8"), !works, "{said:?}");
    }
    let live = content(&base.bin().join("plugins"));
    assert_eq!(live["catalog/entry.json"], "item");
    assert_eq!(live["pandamart.ini"], "player");
    assert_eq!(live["phonemod.ini"], "new");
    play(&base, &["AddPandaMart", "Mods", "ModMenu=Off"]);
    assert!(!plugin.exists());
    for name in ["mods/phonemod-v7.dll", "bin/mods/PhoneModOld.ASI"] {
        tree(&place.root(), &[(name, "manual")]);
        play(&base, on);
        assert!(!plugin.exists());
        assert_eq!(fs::read(place.root().join(name)).unwrap(), b"manual");
        fs::remove_file(place.root().join(name)).unwrap();
    }
}

#[test]
fn pandamart_first_play_reads_a_windows_utf8_bundle_with_mods_off() {
    let mut place = Place::new("first-phone");
    offer(&mut place, "AddPandaMart", "v8", "PandaMart-v8.zip", PHONE);
    bundle(&place, "0.9.8");
    let base = place.base();
    let on = &["AddPandaMart", "ModMenu", "Mods=Off"];
    let live = base.bin().join("plugins/phonemod.asi");
    for (version, works) in [("0.9.8", true), ("0.9.7", false)] {
        let json = format!("\u{feff}{{\"version\":\"{version}\"}}");
        fs::write(place.root().join("vise/vise-bundle.json"), json).unwrap();
        let said = play(&base, on);
        assert_eq!(live.exists(), works, "{version}: {said:?}");
    }
}

#[test]
fn pandamart_keeps_legacy_until_an_automatic_upgrade_can_load() {
    let mut place = Place::new("upgrade");
    offer(
        &mut place,
        "AddPandaMart",
        "v7",
        "PandaMart-v7.zip",
        &[("mods/phonemod-v7.dll", "legacy")],
    );
    update(&place.base(), "AddPandaMart").unwrap();
    age(&place.root().join("addons/AddPandaMart/checked.txt"), 7);
    offer(&mut place, "AddPandaMart", "v8", "PandaMart-v8.zip", PHONE);
    let base = place.base();
    bundle(&place, "0.9.7");
    let on = &["AddPandaMart", "Mods", "AddAutoUpdate", "ModMenu"];
    play(&base, on);
    assert!(base.mods().join("phonemod-v7.dll").is_file());
    bundle(&place, "0.9.8");
    play(&base, on);
    assert!(!base.mods().join("phonemod-v7.dll").exists());
    assert!(base.bin().join("plugins/phonemod.asi").is_file());
    let held = crate::testing::hold(&base.bin().join("plugins"));
    assert!(
        super::super::set_up(
            &base,
            &Script::default(),
            &settings(&["ModMenu=Off"]),
            false
        )
        .is_err()
    );
    drop(held);
    play(&base, &["ModMenu=Off"]);
    assert!(!base.bin().join("plugins/phonemod.asi").exists());
}

#[test]
fn vice_hustling_needs_both_files_and_the_current_bundles_luau() {
    let mut place = Place::new("hustling");
    let key = "AddHustling";
    let files = &[
        ("V/bin/plugins/drug-inv.asi", "drug"),
        ("V/bin/scripts/drug_dealer.luau", "script"),
    ];
    offer(
        &mut place,
        key,
        "1.7.1",
        "VICEHUSTLING-1.7.1.zip",
        &files[..1],
    );
    assert!(update(&place.base(), key).unwrap_err()[0].contains("both"));
    offer(&mut place, key, "1.7.1", "VICEHUSTLING-1.7.1.zip", files);
    let base = place.base();
    update(&base, key).unwrap();
    let on = &[key, "ModMenu"];
    let live = base.bin().join("plugins/drug-inv.asi");
    bundle(&place, "0.5.0");
    tree(&place.root(), &[("bin/plugins/vise-luau.asi", "stale")]);
    assert!(play(&base, on).join(" ").contains("vise-luau"));
    assert!(!live.exists());
    tree(&place.root(), &[("vise/plugins/vise-luau.asi", "bridge")]);
    play(&base, on);
    assert!(live.exists() && base.bin().join("scripts/drug_dealer.luau").exists());
    bundle(&place, "0.4.0");
    assert!(play(&base, on).join(" ").contains("0.5.0"));
    assert!(!live.exists());
}

#[test]
fn multiplayer_uses_only_the_matching_patch_and_stops_on_a_locked_loader() {
    let place = Place::new("patch");
    let base = place.base();
    let ui = Script::default();
    let on = settings(&["ModMenu", "Multiplayer", "Mods=Off"]);
    let setup = |s| super::super::set_up(&base, &ui, s, false);
    tree(&place.root(), &[("vise-patched/vise_core.dll", "rebuilt")]);
    bundle(&place, "0.9.8");
    assert!(!setup(&on).unwrap().menus.vise);
    assert!(ui.told().join(" ").contains("matching multiplayer patch"));
    let core = base.bin().join("vise_core.dll");
    assert!(!core.exists());
    bundle(&place, "0.4.0");
    assert!(setup(&on).unwrap().menus.vise);
    assert_eq!(fs::read(&core).unwrap(), b"rebuilt");
    let held = crate::testing::hold(&base.bin());
    let off = settings(&["ModMenu=Off", "Multiplayer", "Mods=Off"]);
    let busy = setup(&off).unwrap_err();
    assert_eq!(busy, text!("msg.viseBusy").into());
    drop(held);
    assert!(!setup(&off).unwrap().menus.vise);
    assert!(!core.exists());
    bundle(&place, "0.9.8");
    assert!(
        setup(&settings(&["ModMenu", "Multiplayer=Off"]))
            .unwrap()
            .menus
            .vise
    );
    assert_eq!(fs::read(&core).unwrap(), b"core");
}
