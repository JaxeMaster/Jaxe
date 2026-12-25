//! Setups that end before they are done: the launcher is killed, a file cannot be changed, or the player cancels. From
//! every such state, a start without OptiScaler must leave `bin\` as it was before, and one with it must finish.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;

use crate::launch::Opti;
use crate::pairs::Pairs;
use crate::ui::{Done, Script, Stop, Ui};

use super::super::models::walk;
use super::super::opti::{self, Placed, mark_of};
use super::super::packages::Id;
use super::super::{Kit, amdnr, install, under};
use super::cases::left_by_a_kill;
use super::faults::{Install, StopsAfter, install_with_suite};

type Hook = Box<dyn FnMut(&Path) -> io::Result<()>>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// What `place::before` is in tests.
pub fn before(path: &Path) -> io::Result<()> {
    let Some(mut hook) = HOOK.take() else {
        return Ok(());
    };
    let result = hook(path);
    HOOK.set(Some(hook));
    result
}

/// Does `work` with `hook` called ahead of each change to a file.
pub fn watched<T>(
    hook: impl FnMut(&Path) -> io::Result<()> + 'static,
    work: impl FnOnce() -> T,
) -> T {
    HOOK.set(Some(Box::new(hook)));
    let result = work();
    HOOK.set(None);
    result
}

/// The files of a folder by their names below it.
pub type Files = BTreeMap<String, Vec<u8>>;

pub fn files(dir: &Path) -> Files {
    let read = |path: PathBuf| {
        let name = path.strip_prefix(dir).unwrap().display().to_string();
        (name.replace('\\', "/"), fs::read(&path).unwrap())
    };
    walk(dir, 20).into_iter().map(read).collect()
}

pub fn restore(dir: &Path, files: &Files) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    for (name, content) in files {
        write(dir, &name.replace('/', "\\"), content);
    }
}

fn write(dir: &Path, name: &str, content: impl AsRef<[u8]>) {
    let path = under(dir, name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// What a folder had at each moment of `work`, once each, and at last when it was done. A launcher can be killed at any
/// of them. `hook` as for `watched`.
pub fn moments<T>(
    dir: &Path,
    mut hook: impl FnMut(&Path) -> io::Result<()> + 'static,
    work: impl FnOnce() -> T,
) -> (T, Vec<Files>) {
    let seen = Rc::new(RefCell::new(vec![]));
    let (note, folder) = (seen.clone(), dir.to_owned());
    let look = move |path: &Path| {
        note.borrow_mut().push(files(&folder));
        hook(path)
    };
    let result = watched(look, work);
    let mut seen = seen.take();
    seen.push(files(dir));
    seen.dedup();
    (result, seen)
}

const INI: &str = "[FrameGen]\nEnabled=auto\nFGInput=auto\n[Menu]\nShortcutKey = auto\nShortcutKey=auto\n[XeFG]\nInterpolationCount=auto\n";

/// An install with both kinds of OptiScaler to set up, and files of the player's in `bin\`.
fn install() -> Install {
    let install = install_with_suite();
    let kit = &install.kit;
    for (name, text) in [
        ("OptiScaler.ini", INI),
        ("MochizukiNrRuntime.dll", "mochi"),
        (r"OptiScaler\denoiser.dll", "denoiser"),
        (r"FSR4Fast\e.spv", "fast"),
        (r"otterrr\OptiScaler\plugins\OtterRR.asi", "otter"),
        (r"otterrr\OtterRR.ini", "otter ini"),
        (r"otterrr\OtterRR\a.bin", "a"),
        (r"otterrr\OtterRR\b\c.bin", "c"),
    ] {
        write(&kit.amdnr, name, text);
    }
    for (name, text) in [
        (r"optiscaler\OptiScaler.dll", "our dll"),
        (r"optiscaler\OptiScaler.ini", INI),
        (r"optiscaler\plugins\MFGUnlocker.asi", "unlocker"),
        (r"bin\jaxe.exe", "engine"),
        (r"bin\xinput1_4.dll", "a mod"),
        (r"bin\OptiScaler\mine.txt", "the player's"),
    ] {
        write(&kit.root, name, text);
    }
    install
}

fn nr(kit: &Kit, ui: &dyn Ui, proxy: &str, key: &str) -> Done<Placed> {
    let fields = [
        ("Proxy", proxy),
        ("MenuKey", key),
        ("Runtime", "Off"),
        ("OtterRR", "On"),
    ];
    let (mut nr, mut env) = (fields.into_iter().collect(), Pairs::default());
    amdnr::set(kit, ui, &mut nr, &mut env, "jaxe.exe")
}

fn frames(kit: &Kit, ui: &dyn Ui, mode: &str, count: u32) -> Done<Placed> {
    let opti = Opti {
        mode: mode.into(),
        count,
        upscaler: "fsr".into(),
        fsr31: false,
    };
    opti::set(kit, ui, Some(&opti))
}

type Setup = fn(&Kit, &dyn Ui) -> Done<Placed>;

fn on_dxgi(kit: &Kit, ui: &dyn Ui) -> Done<Placed> {
    nr(kit, ui, "dxgi.dll", "Home (default)")
}

fn xefg(kit: &Kit, ui: &dyn Ui) -> Done<Placed> {
    frames(kit, ui, "xefg", 3)
}

/// What `bin\` had before, and the setup that is ended.
const SETUPS: [(&str, &[Setup], Setup); 9] = [
    ("the first AMD-NR", &[], on_dxgi),
    ("the first OptiScaler", &[], xefg),
    ("the first ANR", &[], |kit, ui| frames(kit, ui, "anr", 2)),
    ("other settings", &[on_dxgi], |kit, ui| {
        nr(kit, ui, "dxgi.dll", "Insert")
    }),
    ("another slot", &[on_dxgi], |kit, ui| {
        nr(kit, ui, "winmm.dll", "Home (default)")
    }),
    ("OptiScaler after AMD-NR", &[on_dxgi], xefg),
    ("AMD-NR after OptiScaler", &[xefg], on_dxgi),
    (
        "an ini that was changed in the game",
        &[on_dxgi, |kit, _| {
            write(&kit.bin, "OptiScaler.ini", "[Menu]\r\nShortcutKey=x\r\n");
            Ok(Placed::None)
        }],
        on_dxgi,
    ),
    (
        "a newer package with the same settings",
        &[on_dxgi, |kit, _| {
            write(&kit.amdnr, "OptiScaler.dll", "a newer dll");
            Ok(Placed::None)
        }],
        on_dxgi,
    ),
];

/// Neither launcher takes these away again. The game loads none of them without the proxy.
pub fn is_companion(name: &str) -> bool {
    let folders = ["OptiScaler/", "dlssnr-amd/", "FSR4Fast/", "OtterRR"];
    (folders.iter().any(|f| name.starts_with(f)) || name.ends_with("Runtime.dll"))
        && !name.ends_with("mine.txt")
        || name.starts_with("AMDNRFinalImageFlow.dll")
        || name.starts_with("MochizukiNrRuntime.dll")
}

fn without_companions(mut files: Files) -> Files {
    assert!(!files.contains_key("OptiScaler/proxy.jaxe"));
    files.retain(|name, _| !is_companion(name));
    files
}

/// After a setup that ended with `files` in `bin\`: a start without OptiScaler, and one that wants it again.
fn check(kit: &Kit, files: &Files, good: &[Files], setup: Setup, what: &str) {
    restore(&kit.bin, files);
    let ui = Script::default();
    let placed = opti::set(kit, &ui, None).unwrap();
    assert_eq!(placed, Placed::None);
    let left = without_companions(self::files(&kit.bin));
    assert!(good.contains(&left), "{what} leaves {:?}", names(&left));

    restore(&kit.bin, files);
    assert_eq!(setup(kit, &ui), Ok(Placed::Ours), "{what}");
    is_set_up(kit, what);
    let left = files_left(&self::files(&kit.bin));
    assert_eq!(left, None, "{what}");
    assert!(ui.told().is_empty(), "{what}: {:?}", ui.told());
}

/// What was not finished.
fn files_left(files: &Files) -> Option<String> {
    let mut names = files.keys();
    let is_unfinished = |n: &&String| n.contains("jaxe-part") || n.contains("proxy.jaxe");
    names.find(is_unfinished).cloned()
}

fn names(files: &Files) -> Vec<&String> {
    files.keys().collect()
}

/// One proxy, and the mark of the ini and of its name.
fn is_set_up(kit: &Kit, what: &str) {
    let now = files(&kit.bin);
    let proxies: Vec<_> = opti::PROXIES
        .into_iter()
        .filter(|name| now.contains_key(*name))
        .collect();
    assert_eq!(proxies.len(), 1, "{what}");
    let mark = opti::read_mark(kit).unwrap();
    assert_eq!(mark.proxy.as_deref(), Some(proxies[0]), "{what}");
    let dll = crate::files::sha256(&kit.bin.join(proxies[0])).unwrap();
    assert_eq!(mark.dll.as_ref(), Some(&dll), "{what}");
    let right = mark_of(&now["OptiScaler.ini"], None, "");
    assert_eq!(mark.hash, right.trim_end(), "{what}");
    for name in ["OtterRR/a.bin", "OtterRR/b/c.bin"] {
        assert_eq!(now.contains_key(name), now.contains_key("OtterRR.ini"));
    }
}

/// `bin\` before a setup, and what may be left of it by a start without OptiScaler: the player's files, or what that
/// start makes of the state before.
fn begin(kit: &Kit, earlier: &[Setup]) -> (Files, Vec<Files>) {
    let own = without_companions(files(&kit.bin));
    let ui = Script::default();
    for setup in earlier {
        setup(kit, &ui).unwrap();
    }
    let start = files(&kit.bin);
    opti::set(kit, &ui, None).unwrap();
    let cleaned = without_companions(files(&kit.bin));
    restore(&kit.bin, &start);
    (start, vec![own, cleaned])
}

#[test]
fn a_setup_that_is_killed_at_any_moment_is_cleaned_up_or_finished_by_the_next_start() {
    let mut left = vec![];
    for (name, earlier, setup) in SETUPS {
        let Install { dir: _dir, kit } = &install();
        let (start, good) = begin(kit, earlier);
        let (done, moments) = moments(&kit.bin, |_| Ok(()), || setup(kit, &Script::default()));
        done.unwrap();
        is_set_up(kit, name);
        assert_eq!(files_left(moments.last().unwrap()), None, "{name}");
        assert!(moments.len() > 3, "{name}: {}", moments.len());
        for (i, files) in moments.iter().enumerate() {
            check(kit, files, &good, setup, &format!("{name}, moment {i}"));
            left.push((files.clone(), good.clone()));
        }
        assert_eq!(moments[0], start, "{name}");
    }
    left_by_a_kill(left);
}

#[test]
fn a_setup_with_a_file_that_cannot_be_changed_is_cleaned_up_or_finished_by_the_next_start() {
    for (name, earlier, setup) in SETUPS {
        let Install { dir: _dir, kit } = &install();
        let (start, good) = begin(kit, earlier);
        // One file, or every one from there on.
        for is_lasting in [false, true] {
            for n in 0.. {
                let what = format!("{name}, change {n}");
                restore(&kit.bin, &start);
                let (fail, changes) = fails_at(n, is_lasting);
                let result = watched(fail, || setup(kit, &Script::default()));
                if result.is_ok() {
                    is_set_up(kit, &what);
                }
                check(kit, &files(&kit.bin), &good, setup, &what);
                if *changes.borrow() <= n {
                    assert!(n > 2, "{what}");
                    break;
                }
            }
        }
    }
}

#[test]
fn a_setup_that_is_cancelled_at_any_moment_is_cleaned_up_or_finished_by_the_next_start() {
    for (name, earlier, setup) in SETUPS {
        let Install { dir: _dir, kit } = &install();
        let (start, good) = begin(kit, earlier);
        for n in 0.. {
            let what = format!("{name}, after {n} looks");
            restore(&kit.bin, &start);
            let ui = StopsAfter(Mutex::new((n, || {})));
            let result = setup(kit, &ui);
            check(kit, &files(&kit.bin), &good, setup, &what);
            match result {
                Err(stop) => assert_eq!(stop, Stop::Cancelled, "{what}"),
                Ok(_) => break,
            }
        }
    }
}

/// An error at one change to a file, or at every one from there on, and how many there were.
fn fails_at(
    n: usize,
    is_lasting: bool,
) -> (
    impl FnMut(&Path) -> io::Result<()> + 'static,
    Rc<RefCell<usize>>,
) {
    let changes = Rc::new(RefCell::new(0));
    let count = changes.clone();
    let fail = move |_: &Path| {
        let i = count.replace_with(|i| *i + 1);
        match i == n || is_lasting && i > n {
            true => Err(io::Error::other("the drive is full")),
            false => Ok(()),
        }
    };
    (fail, changes)
}

const PLAYERS: &[u8] = b"ReShade";

/// The player puts DLLs of their own into the slots that `files` leaves empty. No start may change them.
fn players_dlls_stay(kit: &Kit, files: &Files, setup: Setup, what: &str) {
    let mut now = files.clone();
    let mut slots = vec![];
    for name in opti::PROXIES
        .into_iter()
        .filter(|n| !files.contains_key(*n))
    {
        now.insert(name.to_owned(), PLAYERS.to_vec());
        slots.push(name);
    }
    let on_winmm: Setup = |kit, ui| nr(kit, ui, "winmm.dll", "Insert");
    for next in [Some(setup), None, Some(on_dxgi), Some(on_winmm), Some(xefg)] {
        restore(&kit.bin, &now);
        for start in [next, None, next] {
            let ui = Script::default();
            match start {
                Some(setup) => setup(kit, &ui),
                None => opti::set(kit, &ui, None),
            }
            .unwrap();
            for name in &slots {
                let left = fs::read(kit.bin.join(name)).ok();
                assert_eq!(left.as_deref(), Some(PLAYERS), "{what}: {name}");
            }
        }
    }
}

#[test]
fn a_dll_the_player_adds_after_a_setup_was_killed_stays() {
    for (name, earlier, setup) in SETUPS {
        let Install { dir: _dir, kit } = &install();
        begin(kit, earlier);
        let (_, moments) = moments(&kit.bin, |_| Ok(()), || setup(kit, &Script::default()));
        for (i, files) in moments.iter().enumerate() {
            players_dlls_stay(kit, files, setup, &format!("{name}, moment {i}"));
        }
    }
}

#[test]
fn a_setup_that_failed_claims_no_empty_slot_and_a_dll_the_player_adds_stays() {
    for (name, earlier, setup) in SETUPS {
        let Install { dir: _dir, kit } = &install();
        let (start, _) = begin(kit, earlier);
        for is_lasting in [false, true] {
            for n in 0.. {
                let what = format!("{name}, change {n}");
                restore(&kit.bin, &start);
                let (fail, changes) = fails_at(n, is_lasting);
                let _ = watched(fail, || setup(kit, &Script::default()));
                let files = files(&kit.bin);
                // `jaxe.ps1` goes by the ini and the name in the mark alone. It cannot be undone on a drive that
                // fails for good.
                if let Some(slot) = claimed(kit)
                    && !is_lasting
                {
                    assert!(files.contains_key(&slot), "{what}: {slot} is empty");
                }
                players_dlls_stay(kit, &files, setup, &what);
                if *changes.borrow() <= n {
                    break;
                }
            }
        }
    }
}

/// The slot from which `jaxe.ps1` would take whatever is there.
fn claimed(kit: &Kit) -> Option<String> {
    let mark = opti::read_mark(kit)?;
    let ini = crate::files::sha256(&kit.opti_ini()).ok()?;
    mark.proxy.filter(|_| ini.eq_ignore_ascii_case(&mark.hash))
}

#[test]
fn a_dll_the_player_puts_over_the_proxy_stays() {
    for first in [on_dxgi as Setup, xefg] {
        for next in [Some(on_dxgi as Setup), Some(xefg), None] {
            let Install { dir: _dir, kit } = &install();
            let ui = Script::default();
            assert_eq!(first(kit, &ui), Ok(Placed::Ours));
            let slot = claimed(kit).unwrap();
            write(&kit.bin, &slot, PLAYERS);
            match next {
                Some(setup) => setup(kit, &ui),
                None => opti::set(kit, &ui, None),
            }
            .unwrap();
            assert_eq!(fs::read(kit.bin.join(&slot)).unwrap(), PLAYERS);
            // What belonged to the proxy is gone, or it would pass for the settings of the player's file.
            let is_again = next.is_some_and(|next| !std::ptr::fn_addr_eq(next, first));
            assert_eq!(kit.opti_ini().exists(), is_again);
            assert_eq!(kit.opti_mark().exists(), is_again);
        }
    }
}

/// Makes the mark one of `jaxe.ps1`.
fn age_mark(kit: &Kit) {
    let mark = fs::read_to_string(kit.opti_mark()).unwrap();
    let line = mark.lines().next().unwrap();
    fs::write(kit.opti_mark(), format!("{line}\r\n")).unwrap();
}

#[test]
fn a_mark_of_jaxe_ps1_still_names_a_proxy_of_ours_but_no_dll_of_the_players() {
    for first in [on_dxgi as Setup, xefg] {
        let Install { dir: _dir, kit } = &install();
        let ui = Script::default();
        let own = without_companions(files(&kit.bin));
        first(kit, &ui).unwrap();
        age_mark(kit);
        let slot = claimed(kit).unwrap();
        let old = files(&kit.bin);
        for next in [first, on_dxgi, xefg] {
            restore(&kit.bin, &old);
            assert_eq!(next(kit, &ui), Ok(Placed::Ours));
            is_set_up(kit, &slot);
        }
        restore(&kit.bin, &old);
        opti::set(kit, &ui, None).unwrap();
        assert_eq!(without_companions(files(&kit.bin)), own);

        for next in [Some(first), None] {
            restore(&kit.bin, &old);
            write(&kit.bin, &slot, PLAYERS);
            match next {
                Some(next) => next(kit, &ui),
                None => opti::set(kit, &ui, None),
            }
            .unwrap();
            let mut left = without_companions(files(&kit.bin));
            assert_eq!(left.remove(&slot).as_deref(), Some(PLAYERS));
            assert_eq!(left, own);
        }
    }
}

#[test]
fn an_update_of_the_package_does_not_make_the_proxy_of_jaxe_ps1_a_dll_of_the_players() {
    for is_changed in [false, true] {
        let Install { dir, kit } = &install();
        let ui = Script::default();
        on_dxgi(kit, &ui).unwrap();
        if is_changed {
            write(&kit.bin, "OptiScaler.ini", "[Menu]\r\nShortcutKey=x\r\n");
        }
        age_mark(kit);
        let archive = dir.path().join("suite.zip");
        let package = kit.package(Id::Suite);
        let claim = claimed(kit);
        install::install(kit, &ui, &package, &archive).unwrap();
        assert_eq!(claimed(kit), claim);
        let old = files(&kit.bin);
        assert_eq!(old["dxgi.dll"], b"old dll");
        assert_eq!(on_dxgi(kit, &ui), Ok(Placed::Ours));
        is_set_up(kit, "after the update");
        assert_eq!(files(&kit.bin)["dxgi.dll"], b"suite dll");
        restore(&kit.bin, &old);
        opti::set(kit, &ui, None).unwrap();
        assert_eq!(kit.bin.join("dxgi.dll").exists(), is_changed);
        assert!(ui.told().is_empty());
    }
}

/// A DLL with this text in its version information.
fn dll_with(text: &str) -> Vec<u8> {
    let text = format!("ProductName\0\0{text}\0");
    let text = text.encode_utf16().flat_map(u16::to_le_bytes);
    [b"MZ of an older version".to_vec(), text.collect()].concat()
}

#[test]
fn an_optiscaler_no_package_has_any_more_goes_when_a_mark_of_jaxe_ps1_names_it() {
    for first in [on_dxgi as Setup, xefg] {
        let Install { dir: _dir, kit } = &install();
        let ui = Script::default();
        let own = without_companions(files(&kit.bin));
        first(kit, &ui).unwrap();
        age_mark(kit);
        let slot = claimed(kit).unwrap();
        let old = files(&kit.bin);
        for (dll, is_ours) in [
            (dll_with("OptiScaler"), true),
            (dll_with("Made-up tool for OptiScaler"), false),
            (b"works with OptiScaler".to_vec(), false),
        ] {
            restore(&kit.bin, &old);
            write(&kit.bin, &slot, &dll);
            opti::set(kit, &ui, None).unwrap();
            let mut left = without_companions(files(&kit.bin));
            assert_eq!(left.remove(&slot), (!is_ours).then(|| dll.clone()));
            assert_eq!(left, own);

            restore(&kit.bin, &old);
            write(&kit.bin, &slot, &dll);
            let placed = first(kit, &ui).unwrap();
            assert_eq!(placed == Placed::Ours, is_ours);
            assert_eq!(files(&kit.bin)[&slot] == dll, !is_ours);
        }
        // A mark of this launcher has the hash of its proxy, and the name of the product is not enough.
        restore(&kit.bin, &own);
        first(kit, &ui).unwrap();
        write(&kit.bin, &slot, dll_with("OptiScaler"));
        opti::set(kit, &ui, None).unwrap();
        assert_eq!(files(&kit.bin)[&slot], dll_with("OptiScaler"));
    }
}

#[test]
fn a_dll_that_comes_into_the_slot_during_a_setup_stays() {
    for (name, earlier, setup) in SETUPS {
        let Install { dir: _dir, kit } = &install();
        let (start, _) = begin(kit, earlier);
        let mut refused = 0;
        for n in 0.. {
            let what = format!("{name}, change {n}");
            restore(&kit.bin, &start);
            let added = Rc::new(RefCell::new(None));
            let (note, bin, mut i) = (added.clone(), kit.bin.clone(), 0);
            let add = move |_: &Path| {
                i += 1;
                if i == n + 1 {
                    let is_empty = |name: &&str| !bin.join(name).exists();
                    let slots: Vec<_> = opti::PROXIES.into_iter().filter(is_empty).collect();
                    slots.iter().for_each(|name| write(&bin, name, PLAYERS));
                    note.replace(Some(slots));
                }
                Ok(())
            };
            let ui = Script::default();
            let placed = watched(add, || setup(kit, &ui)).unwrap();
            let now = files(&kit.bin);
            assert_eq!(files_left(&now), None, "{what}");
            let Some(slots) = added.take() else {
                assert_eq!(placed, Placed::Ours, "{what}");
                break;
            };
            for name in &slots {
                assert_eq!(now[*name], PLAYERS, "{what}: {name}");
            }
            if placed == Placed::Ours {
                assert!(!slots.contains(&&*claimed(kit).unwrap()), "{what}");
                assert!(ui.told().is_empty(), "{what}");
                continue;
            }
            refused += 1;
            assert_eq!(ui.told().len(), 1, "{what}");
            assert_eq!(dlls(&now).len(), slots.len(), "{what}");
            assert!(!kit.opti_ini().exists() && !kit.opti_mark().exists());
        }
        assert!(refused > 0, "{name}");
    }
}

fn companions(files: &Files) -> Files {
    let mut files = files.clone();
    files.retain(|name, _| is_companion(name) && !name.contains("jaxe-part"));
    files.remove("OptiScaler/proxy.jaxe");
    files
}

/// Packages that were updated since the setup before.
fn newer(kit: &Kit, is_same_proxy: bool) {
    for (name, text) in [
        ("AMDNRFinalImageFlow.dll", "a newer flow"),
        ("MochizukiNrRuntime.dll", "a newer mochi"),
        (r"OptiScaler\denoiser.dll", "a newer denoiser"),
        (r"dlssnr-amd\shaders\a.spv", "a newer shader"),
        (r"FSR4Fast\e.spv", "a newer one"),
        (r"otterrr\OptiScaler\plugins\OtterRR.asi", "a newer otter"),
    ] {
        write(&kit.amdnr, name, text);
    }
    write(&kit.root, r"optiscaler\plugins\MFGUnlocker.asi", "newer");
    if !is_same_proxy {
        write(&kit.amdnr, "OptiScaler.dll", "a newer dll");
        write(&kit.root, r"optiscaler\OptiScaler.dll", "our newer dll");
    }
}

#[test]
fn a_setup_that_ends_early_leaves_no_proxy_beside_files_of_two_versions() {
    for (earlier, setup) in [(on_dxgi as Setup, on_dxgi as Setup), (xefg, xefg)] {
        for is_same_proxy in [false, true] {
            let Install { dir: _dir, kit } = &install();
            earlier(kit, &Script::default()).unwrap();
            let start = files(&kit.bin);
            newer(kit, is_same_proxy);
            let (done, moments) = moments(&kit.bin, |_| Ok(()), || setup(kit, &Script::default()));
            assert_eq!(done, Ok(Placed::Ours));
            let end = moments.last().unwrap().clone();
            let versions = [&start, &end].map(|files| (dlls(files), companions(files)));
            assert_ne!(versions[0].1, versions[1].1);
            let check = |files: &Files, what: &str| {
                let now = (dlls(files), companions(files));
                let changed = names(&now.1);
                assert!(
                    now.0.is_empty() || versions.contains(&now),
                    "{what}: {changed:?}"
                );
            };
            for (i, files) in moments.iter().enumerate() {
                check(files, &format!("moment {i}"));
            }
            for is_lasting in [false, true] {
                for n in 0.. {
                    restore(&kit.bin, &start);
                    let (fail, changes) = fails_at(n, is_lasting);
                    let _ = watched(fail, || setup(kit, &Script::default()));
                    check(&files(&kit.bin), &format!("change {n}, {is_lasting}"));
                    if *changes.borrow() <= n {
                        break;
                    }
                }
            }
            for n in 0.. {
                restore(&kit.bin, &start);
                let result = setup(kit, &StopsAfter(Mutex::new((n, || {}))));
                check(&files(&kit.bin), &format!("after {n} looks"));
                if result.is_ok() {
                    break;
                }
            }
        }
    }
}

fn dlls(files: &Files) -> Files {
    let mut files = files.clone();
    files.retain(|name, _| opti::PROXIES.contains(&name.as_str()));
    files
}

#[test]
fn a_start_with_nothing_new_changes_no_file() {
    for setup in [on_dxgi as Setup, xefg] {
        let Install { dir: _dir, kit } = &install();
        setup(kit, &Script::default()).unwrap();
        let never = |path: &Path| panic!("{}", path.display());
        let again = watched(never, || setup(kit, &Script::default()));
        assert_eq!(again, Ok(Placed::Ours));
    }
}

#[test]
fn a_loaded_proxy_is_moved_aside_when_only_the_settings_change() {
    let Install { dir: _dir, kit } = &install();
    let ui = Script::default();
    on_dxgi(kit, &ui).unwrap();
    let before = files(&kit.bin);
    let slot = kit.bin.join("dxgi.dll");
    let loaded = move |path: &Path| match path == slot && slot.exists() {
        true => Err(io::Error::from_raw_os_error(32)),
        false => Ok(()),
    };
    watched(loaded, || nr(kit, &ui, "dxgi.dll", "Insert")).unwrap();
    is_set_up(kit, "loaded");
    assert_ne!(files(&kit.bin)["OptiScaler.ini"], before["OptiScaler.ini"]);
    assert!(ui.told().is_empty());
}

#[test]
fn a_dll_of_the_players_in_the_slot_stays_and_the_launcher_does_without() {
    let Install { dir: _dir, kit } = &install();
    let ui = Script::default();
    on_dxgi(kit, &ui).unwrap();
    write(&kit.bin, "winmm.dll", "ReShade");
    let fields = [("Proxy", "winmm.dll"), ("Runtime", "Off")];
    let (mut nr, mut env) = (fields.into_iter().collect(), Pairs::default());
    let own = Placed::Own {
        makes_frames: false,
    };
    assert_eq!(amdnr::set(kit, &ui, &mut nr, &mut env, "jaxe.exe"), Ok(own));
    // The setup in the other slot is gone, or the game would load it without the picks it belongs to.
    let left = without_companions(files(&kit.bin));
    assert_eq!(
        names(&left),
        [
            "OptiScaler/mine.txt",
            "jaxe.exe",
            "winmm.dll",
            "xinput1_4.dll"
        ]
    );
    assert_eq!(left["winmm.dll"], b"ReShade");
    assert!(env.is_empty());
    let opti = Opti {
        mode: "xefg".into(),
        count: 3,
        upscaler: "fsr".into(),
        fsr31: false,
    };
    assert_eq!(opti::set(kit, &ui, Some(&opti)), Ok(own));
    assert_eq!(without_companions(files(&kit.bin)), left);
    let told = ui.told();
    assert_eq!(told.len(), 2);
    assert!(told[0].contains("winmm.dll in bin") && told[0].contains("AMD-NR"));
    assert!(told[1].contains("winmm.dll in bin") && told[1].contains("2x"));
    // One that a launcher left there without its mark is no such file.
    write(&kit.bin, "winmm.dll", "old dll");
    self::nr(kit, &ui, "winmm.dll", "Insert").unwrap();
    is_set_up(kit, "without a mark");
}

#[test]
fn half_of_native_mochi_does_not_pass_for_a_whole_one_and_read_only_files_are_replaced() {
    let Install { dir, mut kit } = install();
    let from = dir.path().join("nr");
    // A runtime of the right version with old and missing files.
    for (name, old) in [
        (r"dlssnr-amd\a.nra", None),
        (r"dlssnr-amd\aco\rdna3\d3d12_outer.nra", None),
        (r"dlssnr-amd\aco\rdna4\d3d12_outer.nra", Some("old")),
        (r"dlssnr-amd\z.nra", None),
        (r"licenses\a.txt", Some("old")),
        ("dlssnr_extract_model.exe", Some("program")),
        ("vodka_nr.dll", Some("dll")),
    ] {
        let new = match name.contains('\\') {
            true => "new",
            false => old.unwrap(),
        };
        write(&from, name, new);
        if let Some(old) = old {
            write(&kit.native(), name, old);
            protect(&under(&kit.native(), name));
        }
    }
    let hash = |name| {
        let hash = crate::files::sha256(&from.join(name)).unwrap();
        &*Box::leak(hash.into_boxed_str())
    };
    kit.pins.native_dll = hash("vodka_nr.dll");
    kit.pins.native_extractor = hash("dlssnr_extract_model.exe");
    let native = kit.native();
    let (done, moments) = moments(&native, |_| Ok(()), || kit.put_native(&from));
    assert!(done.unwrap());
    let new = files(&from);
    assert_eq!(files(&native), new);
    for files in moments {
        restore(&native, &files);
        let is_all = new.iter().all(|(name, c)| files.get(name) == Some(c));
        assert_eq!(
            kit.is_native_runtime(&native),
            is_all,
            "{:?}",
            self::names(&files)
        );
    }
}

/// Makes a file read-only.
pub fn protect(path: &Path) {
    let mut rights = fs::metadata(path).unwrap().permissions();
    rights.set_readonly(true);
    fs::set_permissions(path, rights).unwrap();
}
