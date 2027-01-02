//! OptiScaler beside the engine, for the frame generation picks that need it. Its proxy DLL is in `bin\` only while such
//! a pick is on. `OptiScaler.jaxe` marks what a launcher wrote: the SHA-256 of `OptiScaler.ini`, and after a `|` the
//! name of the proxy when AMD-NR put it there. Without the mark the files are the player's own and stay. A second line,
//! which `jaxe.ps1` neither writes nor reads, has the SHA-256 of the proxy: the player can put another DLL there.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::files;
use crate::launch::Opti;
use crate::settings::Settings;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Stop, Ui};

use super::Kit;
use super::optini::{self, Changes, Form, entry, header};
use super::place;

/// The proxy without a name in the mark.
pub const PROXY: &str = "winmm.dll";
pub const PROXIES: [&str; 5] = [PROXY, "dxgi.dll", "d3d12.dll", "winhttp.dll", "version.dll"];

/// What there is of OptiScaler for this start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placed {
    Ours,
    /// Nothing is wanted, or the package is not there.
    None,
    /// The player installed one, or another DLL in its place: it stays as it is, and may make frames itself.
    Own {
        makes_frames: bool,
    },
}

impl Kit {
    pub fn opti_ini(&self) -> PathBuf {
        self.bin.join("OptiScaler.ini")
    }

    pub fn opti_mark(&self) -> PathBuf {
        self.bin.join("OptiScaler.jaxe")
    }

    /// Where the proxy waits while the ini changes. Nothing loads it from there.
    fn opti_spare(&self) -> PathBuf {
        self.bin.join("OptiScaler").join("proxy.jaxe")
    }

    /// The launcher's own build, for the frame generation picks.
    fn opti_dll(&self) -> PathBuf {
        self.root.join("optiscaler").join("OptiScaler.dll")
    }

    /// Whether the player installed an OptiScaler.
    pub fn has_own_opti(&self) -> bool {
        self.opti_ini().exists() && !self.opti_mark().exists()
    }

    fn has_xess_upscaler(&self) -> bool {
        self.bin.join("xess").join("libxess.dll").exists()
    }
}

/// `Repair-OwnOptiScaler`: a player's own OptiScaler mostly broke XeSS and the upscalers through its defaults: GPU
/// spoofing (the layer then takes the AMD card for another and drops its fixes for AMD) and XeSS looked for in `bin\`
/// instead of `bin\xess\`. Says what it changed. The player's file is kept once as `OptiScaler.ini.before-jaxe`.
pub fn repair_own(kit: &Kit, settings: &Settings) -> io::Result<Vec<String>> {
    if settings.is("FixOwnOpti", "Off") || !kit.has_own_opti() {
        return Ok(vec![]);
    }
    let mut want = Changes::default();
    want.section(
        "Spoofing",
        &[("Dxgi", "false"), ("StreamlineSpoofing", "false")],
    );
    if kit.has_xess_upscaler() {
        want.section("Libraries", &[("XeSSPath", r"xess\libxess.dll")]);
    }
    let ini = kit.opti_ini();
    let text = optini::read(&ini)?;
    let mut section = "";
    let mut changed = vec![];
    let mut repair = |line| {
        if let Some(name) = header(line, Form::Tight) {
            section = name;
        } else if let Some((key, _, value)) = entry(line)
            && let Some(right) = want.get(section, key)
            && !value.eq_ignore_ascii_case(right)
        {
            changed.push(format!("{key}={right}"));
            return format!("{key}={right}");
        }
        line.to_owned()
    };
    let lines: Vec<_> = text.lines().map(&mut repair).collect();
    if changed.is_empty() {
        return Ok(changed);
    }
    let mut before = ini.clone().into_os_string();
    before.push(".before-jaxe");
    if !Path::new(&before).exists() {
        place::copy(&ini, Path::new(&before))?;
    }
    files::write_whole(&ini, &optini::bytes(&lines))?;
    Ok(changed)
}

/// `Test-OwnOptiFg`: whether this `OptiScaler.ini` makes frames itself: an input other than auto and nofg, and not
/// turned off. One kept only for AMD-NR or an upscaler leaves the launcher's frame generation on.
pub fn makes_frames(ini: &Path) -> bool {
    let Ok(text) = optini::read(ini) else {
        return true;
    };
    let (mut section, mut on, mut input, mut output) = ("", "", "", "");
    for line in text.lines() {
        let line = line.trim_start();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.split_once(']')) {
            section = name.0;
        } else if section.eq_ignore_ascii_case("FrameGen")
            && let Some((key, _, value)) = entry(line)
        {
            let end = value.find(|c: char| c == ';' || c.is_whitespace());
            let value = &value[..end.unwrap_or(value.len())];
            let slot = match () {
                () if key.eq_ignore_ascii_case("Enabled") => &mut on,
                () if key.eq_ignore_ascii_case("FGInput") => &mut input,
                () if key.eq_ignore_ascii_case("FGOutput") => &mut output,
                () => continue,
            };
            *slot = value;
        }
    }
    let is = |value: &str, names: &[&str]| names.iter().any(|n| value.eq_ignore_ascii_case(n));
    !is(on, &["false"]) && !is(input, &["", "auto", "nofg"]) && !is(output, &["nofg"])
}

fn supports_provider(kit: &Kit, opti: &Opti) -> bool {
    let Ok(template) = optini::read(&kit.root.join("optiscaler/OptiScaler.ini")) else {
        return false;
    };
    if !super::provider::template(&template, opti.mode == "lite") {
        return false;
    }
    super::provider::available(&kit.bin, &kit.local, &opti.mode, opti.count, files::sha256)
        .unwrap_or(false)
}

/// `Set-OptiScaler`: the launcher's own build (`optiscaler\`) set up for this pick, or taken away again.
pub fn set(kit: &Kit, ui: &dyn Ui, opti: Option<&Opti>) -> Done<Placed> {
    let Some(opti) = opti else {
        clean(kit, ui)?;
        return Ok(Placed::None);
    };
    if kit.has_own_opti() {
        let makes_frames = makes_frames(&kit.opti_ini());
        if makes_frames {
            ui.say(Kind::Info, vec![text!("neural.ownFrames")]);
        }
        return Ok(Placed::Own { makes_frames });
    }
    if super::provider::module(&opti.mode).is_some() {
        let own = || Placed::Own {
            makes_frames: makes_frames(&kit.opti_ini()),
        };
        if kit.opti_mark().exists() {
            let Some(mark) = read_mark(kit) else {
                return Ok(own());
            };
            if !files::sha256(&kit.opti_ini())
                .is_ok_and(|hash| hash.eq_ignore_ascii_case(&mark.hash))
            {
                return Ok(own());
            }
            let Some(name) = mark
                .proxy
                .as_deref()
                .filter(|n| PROXIES.iter().any(|p| p.eq_ignore_ascii_case(n)))
            else {
                return Ok(own());
            };
            if !name.eq_ignore_ascii_case(PROXY) {
                clean(kit, ui)?;
            }
        }
        if kit.bin.join(PROXY).exists() && !kit.opti_mark().exists() {
            return Ok(own());
        }
        if !supports_provider(kit, opti) {
            clean(kit, ui)?;
            return Ok(Placed::None);
        }
    }
    if !kit.opti_dll().exists() {
        clean(kit, ui)?;
        return Ok(Placed::None);
    }
    if !is_free(kit, ui, PROXY)? {
        return refuse(kit, ui, PROXY, text!("neural.slotOpti"));
    }
    let is_placed = change(kit, ui, |first| files_for(kit, ui, opti, first))?;
    if !is_placed {
        return refuse(kit, ui, PROXY, text!("neural.slotOpti"));
    }
    Ok(Placed::Ours)
}

/// The files of a pick, and at last the proxy. `false` when another file took its place.
fn files_for(kit: &Kit, ui: &dyn Ui, opti: &Opti, first: &dyn Fn() -> Done) -> Done<bool> {
    let from = kit.root.join("optiscaler");
    let own = kit.bin.join("OptiScaler");
    fs::create_dir_all(own.join("plugins"))?;
    if !is_anr(opti) && super::provider::module(&opti.mode).is_none() {
        // The MFG Unlocker (MIT) for 3x and 4x on any card. OptiScaler loads its own XeSS files from bin\OptiScaler\,
        // or the unlocker's hooks never see jaxe's calls and the limit of 2x holds.
        let unlocker = from.join("plugins").join("MFGUnlocker.asi");
        if unlocker.exists() {
            let target = own.join("plugins").join("MFGUnlocker.asi");
            place::update(ui, &target, &unlocker, false, first)?;
        }
        for name in ["libxess_fg.dll", "libxell.dll"] {
            let (source, target) = (kit.bin.join("xess").join(name), own.join(name));
            let time = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
            if source.is_file() && time(&target) != time(&source) {
                place::update(ui, &target, &source, true, first)?;
            }
        }
    }
    let text = optini::read(&from.join("OptiScaler.ini"))?;
    let mut lines = optini::rewrite(&text, &wanted(kit, opti), Form::Tight);
    if opti.mode == "noexcuse" {
        lines.extend([
            String::new(),
            "[Plugin.NoExcuse-SR]".to_owned(),
            format!("SrMode={}", opti.count),
        ]);
    }
    put(kit, ui, &lines, None, &kit.opti_dll(), first)
}

fn is_anr(opti: &Opti) -> bool {
    opti.mode.eq_ignore_ascii_case("anr")
}

/// The values for `optiscaler\OptiScaler.ini`. GPU spoofing stays off, or the layer would take an AMD card for another
/// and drop its fixes against crashes.
fn wanted(kit: &Kit, opti: &Opti) -> Changes {
    let mut set = Changes::default();
    let upscaler = if opti.upscaler.eq_ignore_ascii_case("xess") {
        "xess"
    } else {
        "ffx"
    };
    set.section("Upscalers", &[("Dx12Upscaler", upscaler)]);
    set.section(
        "Spoofing",
        &[("Dxgi", "false"), ("StreamlineSpoofing", "false")],
    );
    set.section("Libraries", &FSR_FILES);
    if kit.has_xess_upscaler() {
        set.set("Libraries", "XeSSPath", r"xess\libxess.dll");
    }
    set.section("Log", &[("LogToFile", "false")]);
    if opti.fsr31 {
        set.section("FSR", &[("UpscalerIndex", "1")]);
    }
    // Home. The mod menu VISE has Insert, OptiScaler's own default.
    set.section("Menu", &[("ShortcutKey", "0x24")]);
    if super::provider::module(&opti.mode).is_some() {
        if opti.mode == "lite" {
            set.section(
                "FSR",
                &[
                    ("UpscalerIndex", "0"),
                    ("Fsr4GpuSupport", "4"),
                    ("Fsr4Model", "3"),
                ],
            );
        } else {
            set.set(
                "Upscalers",
                "Dx12Upscaler",
                if opti.mode == "noexcuse" {
                    "NoExcuse-SR"
                } else {
                    "DittoSR"
                },
            );
            set.set("Libraries", "OptiDllPath", "OptiScaler");
        }
        set.section(
            "Inputs",
            &[
                ("EnableFfxInputs", "true"),
                ("UseFfxInputs", "true"),
                ("EnableDlssInputs", "false"),
                ("EnableXeSSInputs", "false"),
            ],
        );
        set.section(
            "FrameGen",
            &[
                ("Enabled", "false"),
                ("FGInput", "nofg"),
                ("FGOutput", "nofg"),
            ],
        );
        set.section("Plugins", &[("LoadAsiPlugins", "false")]);
        return set;
    }
    if is_anr(opti) {
        set.section(
            "FrameGen",
            &[
                ("Enabled", "true"),
                ("FGInput", "nvngxfg"),
                ("FGOutput", "auto"),
                ("FGNvngxReplacement", "Apex Neural Rendering FG"),
                ("DisableHudless", "false"),
            ],
        );
        // The DLSS input hooks _nvngx.dll for the engine's own calls; the other two keep OptiScaler's sharpening.
        set.section(
            "Inputs",
            &[
                ("EnableDlssInputs", "true"),
                ("EnableXeSSInputs", "true"),
                ("EnableFsr2Inputs", "false"),
                ("EnableFsr3Inputs", "false"),
                ("EnableFfxInputs", "true"),
                ("UseFfxInputs", "true"),
            ],
        );
        set.section(
            "fakenvapi",
            &[
                ("UseFakenvapi", "true"),
                ("ForceReflex", "0"),
                ("LowLatencyInput", "auto"),
                ("LowLatencyOutput", "auto"),
            ],
        );
        set.section("Plugins", &[("LoadAsiPlugins", "false")]);
    } else {
        // The engine's own XeSS frame generation, fed through OptiScaler's. (OptiFG over the engine's upscaler could
        // not make its swap chain over the window's own, and the title stayed at the menu.)
        set.section(
            "FrameGen",
            &[
                ("Enabled", "true"),
                ("FGInput", "xefg"),
                ("FGOutput", "xefg"),
            ],
        );
        let between = (i64::from(opti.count) - 1).to_string();
        set.section(
            "XeFG",
            &[
                ("InterpolationCount", &between),
                ("OverrideInterpolationCount", &between),
                ("IgnoreInitChecks", "true"),
            ],
        );
        set.section("Inputs", &NO_INPUTS);
        set.section("Plugins", &[("LoadAsiPlugins", "true")]);
    }
    set
}

pub const FSR_FILES: [(&str, &str); 3] = [
    ("FfxDx12Path", r"fsr\amd_fidelityfx_loader_dx12.dll"),
    ("FfxDx12SRPath", r"fsr\amd_fidelityfx_upscaler_dx12.dll"),
    (
        "FfxDx12FGPath",
        r"fsr\amd_fidelityfx_framegeneration_dx12.dll",
    ),
];

pub const NO_INPUTS: [(&str, &str); 5] = [
    ("EnableDlssInputs", "false"),
    ("EnableXeSSInputs", "false"),
    ("EnableFsr2Inputs", "false"),
    ("EnableFsr3Inputs", "false"),
    ("EnableFfxInputs", "false"),
];

/// What has the name of a proxy.
enum Slot {
    Empty,
    /// A launcher put it there. With its hash.
    Ours(String),
    Taken,
}

/// Ours is what the mark describes, or what a package has: `jaxe.ps1` leaves a proxy without a mark when it is closed at
/// the wrong moment. It writes no hash into its mark either: then an OptiScaler with the name in it is ours, also of a
/// version no package has any more.
fn slot(kit: &Kit, ui: &dyn Ui, name: &str) -> Done<Slot> {
    let slot = kit.bin.join(name);
    if fs::symlink_metadata(&slot).is_err() {
        return Ok(Slot::Empty);
    }
    if !slot.is_file() {
        return Ok(Slot::Taken);
    }
    let hash = place::hash(ui, &slot)?;
    let is_marked = |mark: Mark| {
        mark.proxy.is_some_and(|p| p.eq_ignore_ascii_case(name))
            && match mark.dll {
                Some(dll) => dll.eq_ignore_ascii_case(&hash),
                None => is_optiscaler(&slot),
            }
    };
    let has_it = |dll: PathBuf| files::sha256(&dll).is_ok_and(|dll| dll == hash);
    let is_ours = read_mark(kit).is_some_and(is_marked)
        || has_it(kit.amdnr.join("OptiScaler.dll"))
        || has_it(kit.opti_dll());
    Ok(match is_ours {
        true => Slot::Ours(hash),
        false => Slot::Taken,
    })
}

/// Whether the version information of a DLL names OptiScaler as the product.
fn is_optiscaler(dll: &Path) -> bool {
    let product: Vec<u8> = "ProductName\0\0OptiScaler\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::read(dll).is_ok_and(|dll| dll.windows(product.len()).any(|part| part == product))
}

/// Whether the proxy may have this name: nothing is there, or a launcher's own. A file that cannot be read stays.
pub fn is_free(kit: &Kit, ui: &dyn Ui, name: &str) -> Done<bool> {
    match slot(kit, ui, name) {
        Err(Stop::Failed(_)) => Ok(false),
        slot => Ok(!matches!(slot?, Slot::Taken)),
    }
}

/// Another program's DLL has the name of the proxy: it stays, and this start does without OptiScaler.
pub fn refuse(kit: &Kit, ui: &dyn Ui, name: &str, instead: Text) -> Done<Placed> {
    clean(kit, ui)?;
    ui.say(Kind::Info, vec![text!("neural.slotTaken", name), instead]);
    // An ini that was changed in the game has just become the player's own.
    let makes_frames = kit.has_own_opti() && makes_frames(&kit.opti_ini());
    Ok(Placed::Own { makes_frames })
}

/// The content of the mark for an ini and a proxy with this name and hash.
pub fn mark_of(ini: &[u8], proxy: Option<&str>, dll: &str) -> String {
    let hash: String = Sha256::digest(ini)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    let name = proxy.map(|p| format!("|{p}")).unwrap_or_default();
    format!("{hash}{name}\r\n{dll}\r\n")
}

/// `OptiScaler.ini` and its mark. The mark is first, for an ini without one passes for the player's own.
pub fn write(kit: &Kit, ini: &[u8], mark: &str) -> io::Result<()> {
    place::write(&kit.opti_mark(), mark.as_bytes())?;
    place::write(&kit.opti_ini(), ini)
}

/// Does `work`, which changes files beside the proxy and at last calls `put`. It gets what must run ahead of its first
/// change: the proxy of an earlier start goes, or the game would load it with files of two versions when this ends half
/// way.
pub fn change(
    kit: &Kit,
    ui: &dyn Ui,
    work: impl FnOnce(&dyn Fn() -> Done) -> Done<bool>,
) -> Done<bool> {
    let withdrawn = RefCell::new(None);
    let first = || {
        let mut withdrawn = withdrawn.borrow_mut();
        withdrawn.get_or_insert_with(|| withdraw(kit, ui)).clone()
    };
    let result = work(&first);
    if result.is_err() {
        disclaim(kit, ui);
    }
    result
}

/// After an error: an ini and a mark without their proxy go. `jaxe.ps1` takes away whatever has the name in them, and
/// that may be a DLL that the player puts there later.
fn disclaim(kit: &Kit, ui: &dyn Ui) {
    let Some(mark) = read_mark(kit) else { return };
    let name = mark.proxy.as_deref().unwrap_or(PROXY);
    if matches!(slot(kit, ui, name), Ok(Slot::Ours(_)) | Err(_)) {
        return;
    }
    let ini = kit.opti_ini();
    let is_ours = files::sha256(&ini).is_ok_and(|ini| ini.eq_ignore_ascii_case(&mark.hash));
    if (is_ours || !ini.exists()) && place::remove(&ini).is_ok() {
        let _ = place::remove(&kit.opti_mark());
    }
}

/// The ini, its mark and `dll` as the proxy. Both launchers take a proxy away only while the mark names it and the ini
/// that is there. So it comes last and goes first: whatever ends this half way, the next start can clean up. `false`
/// when a file of somebody else's has the name by now.
pub fn put(
    kit: &Kit,
    ui: &dyn Ui,
    lines: &[String],
    proxy: Option<&str>,
    dll: &Path,
    first: &dyn Fn() -> Done,
) -> Done<bool> {
    let name = proxy.unwrap_or(PROXY);
    let there = slot(kit, ui, name)?;
    if matches!(there, Slot::Taken) {
        return Ok(false);
    }
    let (path, spare) = (kit.bin.join(name), kit.opti_spare());
    let (ini, hash) = (optini::bytes(lines), place::hash(ui, dll)?);
    let mark = mark_of(&ini, proxy, &hash);
    let has = |path: &Path, content: &[u8]| fs::read(path).is_ok_and(|old| old == content);
    let is_done = has(&kit.opti_mark(), mark.as_bytes())
        && has(&kit.opti_ini(), &ini)
        && matches!(there, Slot::Ours(there) if there == hash);
    if !is_done {
        first()?;
        match slot(kit, ui, name)? {
            Slot::Empty => {}
            // One without a mark.
            Slot::Ours(_) => aside(kit, ui, &path)?,
            Slot::Taken => return Ok(false),
        }
        // All that takes long or can fail comes before the claim to the name.
        let new = match files::sha256(&spare).is_ok_and(|spare| spare == hash) {
            true => spare.clone(),
            false => place::stage(ui, &path, dll)?,
        };
        write(kit, &ini, &mark)?;
        if !place::put_new(ui, &path, &new)? {
            return Ok(false);
        }
    }
    let _ = place::remove(&spare);
    Ok(true)
}

/// Takes the proxy and the ini of an earlier start out. The mark stays for the next ones.
fn withdraw(kit: &Kit, ui: &dyn Ui) -> Done {
    let ini = kit.opti_ini();
    if let Some(mark) = read_mark(kit)
        && let Some(name) = &mark.proxy
        && let Slot::Ours(dll) = slot(kit, ui, name)?
    {
        if ini.is_file() {
            let right = mark_of(&files::patiently(|| fs::read(&ini))?, Some(name), &dll);
            if !right[..64].eq_ignore_ascii_case(&mark.hash) {
                // Changed in the menu of OptiScaler. The mark must be right before the proxy goes.
                place::write(&kit.opti_mark(), right.as_bytes())?;
            }
        }
        aside(kit, ui, &kit.bin.join(name))?;
    }
    place::take(ui, &ini)
}

/// Takes a proxy out of its place. One that is still loaded can be moved, but not deleted.
fn aside(kit: &Kit, ui: &dyn Ui, slot: &Path) -> Done {
    match place::rename(slot, &kit.opti_spare()) {
        Ok(()) => Ok(()),
        Err(_) => place::take(ui, slot),
    }
}

/// Adds the hash of the proxy to a mark of `jaxe.ps1`, before a package is replaced: then nothing else would tell the
/// proxy from a DLL of the player's.
pub fn complete_mark(kit: &Kit, ui: &dyn Ui) -> Done {
    if let Some(mark) = read_mark(kit)
        && mark.dll.is_none()
        && let Some(name) = &mark.proxy
        && let Slot::Ours(dll) = slot(kit, ui, name)?
    {
        let mark = format!("{}|{name}\r\n{dll}\r\n", mark.hash);
        place::write(&kit.opti_mark(), mark.as_bytes())?;
    }
    Ok(())
}

/// What `OptiScaler.jaxe` says.
pub struct Mark {
    /// Of the ini as it was written.
    pub hash: String,
    /// The file name of the proxy. `None` for one that is not a plain name: a mark somebody changed must not lead out
    /// of the folder.
    pub proxy: Option<String>,
    /// The hash of the proxy. `None` in a mark of `jaxe.ps1`.
    pub dll: Option<String>,
}

pub fn read_mark(kit: &Kit) -> Option<Mark> {
    let text = fs::read(kit.opti_mark()).ok()?;
    let text = String::from_utf8_lossy(&text);
    let mut lines = text.lines();
    let line = lines.next().unwrap_or("");
    let (hash, proxy) = line.split_once('|').unwrap_or((line, ""));
    let proxy = match proxy.trim() {
        "" => Some(PROXY),
        name => Some(name).filter(|n| !n.contains(['/', '\\', ':']) && !n.starts_with('.')),
    };
    Some(Mark {
        hash: hash.trim().to_owned(),
        proxy: proxy.map(str::to_owned),
        dll: lines.next().map(|dll| dll.trim().to_owned()),
    })
}

/// Takes away what a launcher wrote, when the ini is still the one its mark names. The same build of OptiScaler that a
/// player put there stays: to go by its bytes alone took manual installs away at every start. So does any other DLL that
/// the player put in the place of the proxy.
fn clean(kit: &Kit, ui: &dyn Ui) -> Done {
    // What a launcher that was killed did not finish. Nothing loads it.
    let _ = place::remove(&kit.opti_spare());
    for name in PROXIES.iter().chain(&["OptiScaler.ini", "OptiScaler.jaxe"]) {
        let _ = place::remove(&place::part_of(&kit.bin.join(name)));
    }
    let Some(mark) = read_mark(kit) else {
        return Ok(());
    };
    let ini = kit.opti_ini();
    if ini.is_file() && files::sha256(&ini)?.eq_ignore_ascii_case(&mark.hash) {
        if let Some(proxy) = &mark.proxy
            && matches!(slot(kit, ui, proxy)?, Slot::Ours(_))
        {
            place::take(ui, &kit.bin.join(proxy))?;
        }
        place::take(ui, &ini)?;
    }
    place::remove(&kit.opti_mark())?;
    Ok(())
}
