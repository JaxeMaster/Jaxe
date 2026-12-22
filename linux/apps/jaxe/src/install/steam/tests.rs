use super::*;

// Steam's binary KeyValues wire format, including an opaque, non-UTF-8 string.
const EXISTING: &[u8] = b"\0shortcuts\0\x000\0\x02appid\0\x01\x02\x03\x84\x01AppName\0Other app\0\x01Exe\0\"/other app\"\0\x01opaque\0\xff\xfe\0\0tags\0\x010\0Favorites\0\x08\x08\x08\x08";

fn entry(bytes: &[u8], name: &str) -> Map {
    let root = vdf::parse(bytes).unwrap();
    let Value::Map(entries) = vdf::get(&root, "shortcuts").unwrap() else {
        panic!("shortcuts map")
    };
    entries
        .iter()
        .find_map(|(_, value)| match value {
            Value::Map(entry) if vdf::get(entry, "AppName") == Some(&vdf::string(name)) => {
                Some(entry.clone())
            }
            _ => None,
        })
        .unwrap()
}

fn launcher() -> Shortcut {
    Shortcut::prepare(
        Target::Launcher,
        Path::new("/opt/Jaxe/jaxe"),
        Path::new("/opt/Jaxe"),
        Path::new("/config with spaces.toml"),
        Some("My \"profile\" $HOME `test`"),
        None,
    )
    .unwrap()
}

#[test]
fn shortcuts_preserve_other_entries_and_user_fields_when_added_again() {
    let shortcut = launcher();
    let (bytes, appid) = shortcut
        .update(EXISTING, Path::new("/steam/config"))
        .unwrap();
    assert_eq!(appid, 0xfdc6cb0c); // Steam CRC32 of the quoted executable followed by the name.
    assert_eq!(entry(&bytes, "Other app"), entry(EXISTING, "Other app"));
    let added = entry(&bytes, "Jaxe Launcher");
    assert_eq!(
        vdf::get(&added, "LaunchOptions"),
        Some(&vdf::string(
            "gui --config \"/config with spaces.toml\" --profile \"My \\\"profile\\\" \\$HOME \\`test\\`\""
        ))
    );
    assert_eq!(vdf::get(&added, "appid"), Some(&vdf::int(appid)));
    let mut root = vdf::parse(&bytes).unwrap();
    let Value::Map(entries) = &mut root[0].1 else {
        unreachable!()
    };
    let Value::Map(added) = &mut entries[1].1 else {
        unreachable!()
    };
    vdf::set(added, "appid", vdf::int(0x87654321));
    vdf::set(added, "LastPlayTime", vdf::int(42));
    vdf::set(
        added,
        "tags",
        Value::Map(vec![(b"0".to_vec(), vdf::string("Favorites"))]),
    );
    let customized = vdf::encode(&root);

    let (updated, id) = shortcut
        .update(&customized, Path::new("/steam/config"))
        .unwrap();
    let (again, _) = shortcut
        .update(&updated, Path::new("/steam/config"))
        .unwrap();

    assert_eq!(id, 0x87654321);
    assert_eq!(again, updated);
    let kept = entry(&updated, "Jaxe Launcher");
    assert_eq!(vdf::get(&kept, "LastPlayTime"), Some(&vdf::int(42)));
    assert_eq!(
        vdf::get(&kept, "tags"),
        vdf::get(&entry(&customized, "Jaxe Launcher"), "tags")
    );
}

#[test]
fn malformed_vdf_is_rejected_without_rewriting_any_account() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    for config in [&a, &b] {
        fs::create_dir(config).unwrap();
    }
    fs::write(a.join("shortcuts.vdf"), EXISTING).unwrap();
    let shortcut = launcher();
    for bad in [
        b"\0shortcuts\0\x08".as_slice(),
        b"\0wrong\0\x08\x08",
        b"\0shortcuts\0\x05bad\0\x08\x08",
        b"\0shortcuts\0\x01oops\0value\0\x08\x08",
    ] {
        fs::write(b.join("shortcuts.vdf"), bad).unwrap();
        assert!(shortcut.write(&[a.clone(), b.clone()], || Ok(())).is_err());
        assert_eq!(fs::read(a.join("shortcuts.vdf")).unwrap(), EXISTING);
        assert_eq!(fs::read(b.join("shortcuts.vdf")).unwrap(), bad);
        assert!(!a.join("grid").exists());
    }
    for length in 1..EXISTING.len() {
        assert!(
            vdf::parse(&EXISTING[..length]).is_err(),
            "truncation at {length}"
        );
    }
    assert_eq!(vdf::encode(&vdf::parse(EXISTING).unwrap()), EXISTING);
}

#[test]
fn both_shortcuts_install_distinct_artwork_and_keep_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let game = dir.path().join("title");
    fs::create_dir(&config).unwrap();
    fs::create_dir(&game).unwrap();
    fs::write(game.join(crate::run::plan::GAME_EXE), []).unwrap();
    fs::write(game.join("xbs_logo_store.png"), jaxe_gui::TITLE_ICON).unwrap();
    fs::write(game.join("xbs_splash.png"), jaxe_gui::TITLE_ICON_LARGE).unwrap();
    fs::write(config.join("shortcuts.vdf"), EXISTING).unwrap();
    let launcher = launcher();
    let title = Shortcut::prepare(
        Target::Title,
        Path::new("/opt/Jaxe/jaxe"),
        Path::new("/opt/Jaxe"),
        Path::new("/config with spaces.toml"),
        None,
        Some(&game),
    )
    .unwrap();

    launcher
        .write(std::slice::from_ref(&config), || Ok(()))
        .unwrap();
    assert_eq!(
        fs::read(config.join("shortcuts.vdf.bak")).unwrap(),
        EXISTING
    );
    let before = fs::read(config.join("shortcuts.vdf")).unwrap();
    title
        .write(std::slice::from_ref(&config), || Ok(()))
        .unwrap();
    let after = fs::read(config.join("shortcuts.vdf")).unwrap();

    assert_eq!(fs::read(config.join("shortcuts.vdf.bak")).unwrap(), before);
    assert_eq!(entry(&after, "Other app"), entry(EXISTING, "Other app"));
    let launcher_entry = entry(&after, "Jaxe Launcher");
    let title_entry = entry(&after, "Jaxe");
    assert_ne!(
        vdf::get(&launcher_entry, "appid"),
        vdf::get(&title_entry, "appid")
    );
    assert_eq!(
        vdf::get(&title_entry, "LaunchOptions"),
        Some(&vdf::string("run --config \"/config with spaces.toml\""))
    );
    for (entry, expected) in [
        (&launcher_entry, jaxe_gui::ICON_LARGE),
        (&title_entry, jaxe_gui::TITLE_ICON),
    ] {
        let Value::String(icon) = vdf::get(entry, "icon").unwrap() else {
            unreachable!()
        };
        assert_eq!(
            fs::read(std::str::from_utf8(icon).unwrap()).unwrap(),
            expected
        );
        let Value::Scalar(2, id) = vdf::get(entry, "appid").unwrap() else {
            unreachable!()
        };
        let id = u32::from_le_bytes(id.as_slice().try_into().unwrap());
        assert_eq!(
            fs::read(config.join(format!("grid/{id}p.png"))).unwrap(),
            expected
        );
        for suffix in ["", "_hero", "_logo"] {
            image::open(config.join(format!("grid/{id}{suffix}.png"))).unwrap();
        }
    }
    assert!(launcher.write(&[], || Ok(())).is_err());
    assert!(
        launcher
            .write(std::slice::from_ref(&config), || anyhow::bail!(
                "Steam running"
            ))
            .is_err()
    );
    assert_eq!(fs::read(config.join("shortcuts.vdf")).unwrap(), after);
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(config.join("jaxe-shortcuts.lock"))
        .unwrap();
    lock.lock().unwrap();
    assert!(
        launcher
            .write(std::slice::from_ref(&config), || Ok(()))
            .is_err()
    );
}

#[test]
fn steam_accounts_are_deduplicated_and_flatpak_and_snap_are_found() {
    let home = tempfile::tempdir().unwrap();
    let native = home.path().join(".local/share/Steam");
    let mut expected = vec![];
    for root in [
        ".local/share/Steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        "snap/steam/common/.local/share/Steam",
    ] {
        for id in ["0", "42", "name"] {
            let config = home
                .path()
                .join(root)
                .join("userdata")
                .join(id)
                .join("config");
            fs::create_dir_all(&config).unwrap();
            if id == "42" {
                expected.push(config.canonicalize().unwrap());
            }
        }
    }
    fs::create_dir(home.path().join(".steam")).unwrap();
    std::os::unix::fs::symlink(native, home.path().join(".steam/root")).unwrap();
    expected.sort();

    assert_eq!(configs(home.path()).unwrap(), expected);
}
