use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use jaxe_core::config::Source;
use serde::{Deserialize, Serialize};

use jaxe_linux::input::pad;

use super::bus::Bus;
use super::driver::{Driver, Gpu};
use super::failure::{At, Failure};
use super::spec::driver_variable;
use crate::settings::{Decided, Family, FastShaders, Launch, Resolved, Settings};

pub const GAME_EXE: &str = "game_scarlett_master.exe";
pub const SHADERS: &str = "shaders.rpf";
pub(crate) const TITLE_DLLS: [&str; 5] = [
    "msvcp140.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "libHttpClient.GDK.dll",
    "Bink2Scarlett.dll",
];
const CONTENT: [&str; 2] = [".rpf", ".ttpf"];
const STARTUP_PACKS: [&str; 3] = [
    "packs.rpf",
    "pack/core_bvh4/core_bvh4.rpf",
    "pack/core_licenses/core_licenses_data.rpf",
];
const SHOWN: usize = 3;
const TITLE_TUNABLES: &str = "glibc.pthread.rseq=0:glibc.malloc.arena_max=2:glibc.malloc.trim_threshold=131072";
const TITLE_MODS_TUNABLES: &str = "glibc.pthread.rseq=0:glibc.malloc.arena_max=2:glibc.malloc.trim_threshold=131072:glibc.rtld.optional_static_tls=8192";
const STEP_TUNABLES: &str = "glibc.pthread.rseq=0";

fn text(bytes: &[u8]) -> String {
    match bytes {
        [0xff, 0xfe, wide @ ..] => {
            let units: Vec<u16> = wide
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn listed(layout: &str) -> Vec<String> {
    let value = |group: &str, name: &str| {
        let key = format!(" {name}=\"");
        let from = group.find(&key)? + key.len();
        let to = from + group[from..].find('"')?;
        Some(group[from..to].replace("&amp;", "&"))
    };
    layout
        .split("<FileGroup")
        .skip(1)
        .filter_map(|rest| {
            let group = &rest[..rest.find('>')?];
            let folder = value(group, "DestinationPath")?;
            let name = value(group, "Include")?;
            if name.contains(['*', '?']) {
                return None;
            }
            let path = format!("{folder}/{name}");
            let parts: Vec<&str> = path.split(['\\', '/']).filter(|part| !part.is_empty()).collect();
            Some(parts.join("/"))
        })
        .collect()
}

fn file(folder: &Path, listed: &str) -> Option<PathBuf> {
    let mut at = folder.to_path_buf();
    for part in listed.split('/') {
        if part == ".." {
            return None;
        }
        let exact = at.join(part);
        at = if exact.exists() {
            exact
        } else {
            std::fs::read_dir(&at).ok()?.flatten()
                .find(|entry| entry.file_name().to_string_lossy().eq_ignore_ascii_case(part))?
                .path()
        };
    }
    at.is_file().then_some(at)
}

fn check_pack(folder: &Path, name: &str) -> Result<(), Failure> {
    let path = file(folder, name).ok_or_else(|| Failure::Game(format!("Missing {name}.")))?;
    let mut header = [0; 16];
    match std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut header)) {
        Ok(()) if header.starts_with(b"9FPR") => Ok(()),
        Err(why) if why.kind() != std::io::ErrorKind::UnexpectedEof => {
            Err(Failure::Game(format!("Cannot read {name}: {why}")))
        }
        _ => Err(Failure::Game(format!("Restore {name} from the original files."))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GameDir(PathBuf);

impl GameDir {
    pub fn check(settings: &Settings, file: &Path) -> Result<Self, Failure> {
        let Some(game) = &settings.game else {
            return Err(Failure::Game(format!(
                "no game: set game = \"/path/to/your/dump\" in {}, or pass --game",
                file.display()
            )));
        };
        if !game.is_dir() {
            return Err(Failure::Game(format!("no game folder at {game}")));
        }
        let missing: Vec<&str> = [GAME_EXE, SHADERS]
            .into_iter()
            .filter(|name| !game.join(name).is_file())
            .collect();
        if !missing.is_empty() {
            return Err(Failure::Game(format!("{game} has no {}", missing.join(" or "))));
        }
        Ok(Self(game.to_path_buf()))
    }

    fn runnable(self) -> Result<(Self, Vec<String>), Failure> {
        let missing: Vec<&str> = TITLE_DLLS.into_iter().filter(|dll| file(&self.0, dll).is_none()).collect();
        if !missing.is_empty() {
            return Err(Failure::Game(format!("{} has no {}", self.0.display(), missing.join(" or "))));
        }
        let lacking = self.archives()?;
        Ok((self, lacking))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    fn archives(&self) -> Result<Vec<String>, Failure> {
        let mut layouts = std::fs::read_dir(&self.0)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                name.starts_with("layout_") && name.ends_with(".xml")
            })
            .filter_map(|entry| std::fs::read(entry.path()).ok())
            .map(|bytes| listed(&text(&bytes)));
        let Some(mut names) = layouts.next() else {
            return Ok(STARTUP_PACKS.into_iter()
                .filter(|name| file(&self.0, name).is_none())
                .map(str::to_owned)
                .collect());
        };
        for other in layouts {
            names.retain(|name| other.contains(name));
        }
        let mut lacking = Vec::new();
        for name in names {
            let lower = name.to_ascii_lowercase();
            if STARTUP_PACKS.contains(&lower.as_str()) {
                check_pack(&self.0, &name)?;
            } else if CONTENT.iter().any(|kind| lower.ends_with(kind)) && file(&self.0, &name).is_none() {
                lacking.push(name);
            }
        }
        lacking.sort();
        lacking.dedup();
        Ok(lacking)
    }

    pub fn exe(&self) -> PathBuf {
        self.0.join(GAME_EXE)
    }

    pub fn build_hash(&self) -> std::io::Result<String> {
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(std::fs::File::open(self.exe())?)?;
        Ok(hasher.finalize().to_hex().to_string())
    }

    pub fn is_retail_build(&self) -> bool {
        self.build_hash()
            .is_ok_and(|hash| hash.eq_ignore_ascii_case(jaxe_game::RETAIL_BLAKE3))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub(crate) digest: String,
    nvidia: bool,
}

impl Stamp {
    pub fn inputs(&self, game: &Path) -> jaxe_gpu::d3d12x::precompile::Inputs {
        jaxe_gpu::d3d12x::precompile::Inputs::new(&self.digest, self.nvidia.then_some(game))
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Steps {
    pub exe: PathBuf,
    pub env: BTreeMap<String, String>,
    pub game: GameDir,
    pub stamp: Stamp,
    pub memory_mib: u64,
    pub scoped: bool,
    pub settings: Settings,
    pub decided: Decided,
}

pub enum Note {
    Mesa(String),
    Graphics(crate::setup::Step, String),
    Hud,
    Memory,
    Settings(String),
    /// Resizable BAR is off on the card the run lands on.
    Rebar(String),
    PageTables(String),
    Files(usize, String),
    /// A connected pad whose effects this user may not send: the udev rule that hands it over,
    /// written where the fix command can install it from.
    Controller(Controller),
}

pub struct Controller {
    pub name: String,
    /// What stays off: trigger effects and the light bar, or rumble.
    pub off: &'static str,
    pub rule: PathBuf,
}

impl Controller {
    /// The command that installs the rule and applies it to pads already connected.
    pub fn command(&self) -> String {
        fix_command(&self.rule, &jaxe_core::paths::home())
    }
}

/// Characters a POSIX shell takes literally in a word.
fn shell_safe(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+,:=@%".contains(c))
}

/// `rule` as one shell word: `~/…` when it lies under `home` and the rest needs no quoting (the
/// tilde must stay unquoted to expand), else the full path, single-quoted unless it needs none.
fn shell_path(rule: &Path, home: &Path) -> String {
    if let Ok(inside) = rule.strip_prefix(home)
        && let Some(inside) = inside.to_str()
        && shell_safe(inside)
    {
        return format!("~/{inside}");
    }
    let full = rule.to_string_lossy();
    if shell_safe(&full) {
        full.into_owned()
    } else {
        format!("'{}'", full.replace('\'', r"'\''"))
    }
}

fn fix_command(rule: &Path, home: &Path) -> String {
    format!(
        "sudo install -m 0644 {} /etc/udev/rules.d/ && sudo udevadm control --reload-rules && sudo udevadm trigger",
        shell_path(rule, home)
    )
}

/// The udev rule that lets this user write a pad's hidraw node, by the pad's kind.
fn udev_rule(kind: pad::Kind) -> Option<(&'static str, &'static str, &'static str)> {
    match kind {
        pad::Kind::DualSense | pad::Kind::DualSenseEdge => Some((
            "70-dualsense.rules",
            include_str!("../../../../udev/70-dualsense.rules"),
            "Trigger effects and the light bar are off",
        )),
        pad::Kind::Ultimate2 => {
            Some(("70-8bitdo.rules", include_str!("../../../../udev/70-8bitdo.rules"), "Rumble is off"))
        }
        _ => None,
    }
}

/// The first connected pad whose outputs this user may not write, with its rule copied into Jaxe's
/// data folder for the fix command to install.
fn controller_note() -> Option<Note> {
    let pads = pad::scan(Path::new("/dev"), Path::new("/sys"));
    let (found, (file, text, off)) = pads
        .iter()
        .filter(|found| pad::access_problem(found).is_some())
        .find_map(|found| udev_rule(found.kind).map(|rule| (found, rule)))?;
    let rule = jaxe_core::paths::data_home().join("udev").join(file);
    if std::fs::read_to_string(&rule).ok().as_deref() != Some(text) {
        std::fs::create_dir_all(rule.parent()?).ok()?;
        std::fs::write(&rule, text).ok()?;
    }
    Some(Note::Controller(Controller { name: found.name.clone(), off, rule }))
}

impl Note {
    /// The card's bus, with resizable BAR off.
    pub fn rebar(bus: &Bus) -> Self {
        let cost = if bus.runs_out() {
            "where it runs out and the GPU is lost within seconds of play"
        } else {
            "which costs frame rate"
        };
        Self::Rebar(format!(
            "resizable BAR is off: the CPU reaches {} MB of the card's memory, so the title's memory stays in system RAM, \
             {cost}. Turn on Above 4G Decoding and Re-Size BAR (Smart Access Memory) in the BIOS, with CSM off",
            bus.window >> 20
        ))
    }

    pub fn page_tables(mode: i32) -> Self {
        Self::PageTables(format!(
            "amdgpu.vm_update_mode={mode}: the kernel waits for the card to finish its queued work before each change to \
             the title's GPU memory, which happens many times a second, so the title stutters. Remove \
             amdgpu.vm_update_mode from the kernel command line"
        ))
    }

    pub fn files(game: &GameDir, lacking: &[String]) -> Self {
        let shown: Vec<&str> = lacking.iter().take(SHOWN).map(String::as_str).collect();
        let more = match lacking.len().saturating_sub(SHOWN) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        let text = format!(
            "title files: {} lacks {}{more}, so the title may stop during startup",
            game.path().display(),
            shown.join(", ")
        );
        Self::Files(lacking.len(), text)
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Mesa(text)
            | Self::Graphics(_, text)
            | Self::Settings(text)
            | Self::Rebar(text)
            | Self::PageTables(text)
            | Self::Files(_, text) => text,
            Self::Hud => "hud: display.hud is on but MangoHud is not installed: the game runs with no overlay",
            Self::Memory => "memory: no systemd user session available to set a separate limit",
            Self::Controller(_) => "controller: this user may not write the pad's hidraw node; install its udev rule",
        }
    }
}

pub struct Plan {
    pub settings: Settings,
    pub decided: Decided,
    pub exe: PathBuf,
    pub game: GameDir,
    pub gpus: Vec<Gpu>,
    /// How the card the title runs on reaches the CPU, when it hangs off a PCIe link.
    pub bus: Option<Bus>,
    pub driver: Driver,
    pub scope: bool,
    pub memory_max_mib: u64,
    /// The memory a shader pass may use when no title runs beside it.
    pub compile_memory_max_mib: u64,
    pub stamp: Stamp,
    pub notes: Vec<Note>,
}

pub fn on_path(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(tool).is_file()))
}

pub(crate) fn available_ram_mib() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .unwrap_or(0)
        / 1024
}

/// The memory a step may use out of `available`, keeping `reserve` free; never under 2 GiB.
fn budget(available: u64, reserve: u64) -> u64 {
    available.saturating_sub(reserve).max(2048)
}

/// `mods`: the title loads a mod from `title.mods`.
fn env(settings: &Settings, driver: &Driver, title: bool, mods: bool) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let mut set = |key: &str, value: &str| {
        env.insert(key.to_owned(), value.to_owned());
    };
    set("SDL_JOYSTICK_DISABLE_UDEV", "1");
    set("DISABLE_LSFGVK", "1");
    let tunables = if !title {
        STEP_TUNABLES
    } else if mods {
        TITLE_MODS_TUNABLES
    } else {
        TITLE_TUNABLES
    };
    set("GLIBC_TUNABLES", tunables);
    set("PULSE_PROP_OVERRIDE", "application.name=Jaxe");
    if title && settings.display.hud {
        set("MANGOHUD", "1");
        if let Some(config) = &settings.display.hud_config {
            set("MANGOHUD_CONFIGFILE", &config.to_string_lossy());
        }
    } else {
        set("MANGOHUD", "0");
        set("DISABLE_MANGOHUD", "1");
    }
    env.extend(dlssg_env(settings, driver, std::env::var_os("VK_ADD_LAYER_PATH")));
    env.extend(driver.env(settings));
    env
}

fn dlssg_env(settings: &Settings, driver: &Driver, layer_path: Option<std::ffi::OsString>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let mode = settings.display.frame_generation.dlssg();
    if !settings.prepare_dlssg() || driver.is_proprietary_nvidia(settings) {
        return env;
    }
    let layer = settings.paths.dlssg().join(jaxe_gpu::vk::dlssg::LAYER_FOLDER);
    let before = layer_path.into_iter().flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>());
    let paths: Vec<PathBuf> = std::iter::once(layer.clone()).chain(before.filter(|p| *p != layer)).collect();
    if let Ok(joined) = std::env::join_paths(paths) {
        env.insert("VK_ADD_LAYER_PATH".to_owned(), joined.to_string_lossy().into_owned());
    }
    env.insert("NVXRT_CACHE".to_owned(), crate::setup::dlssg_cache(settings).to_string_lossy().into_owned());
    env.insert("NVXRT_TEX".to_owned(), "hw".to_owned());
    env.insert("NVXRT_ACC".to_owned(), "fast".to_owned());
    if mode == jaxe_gpu::vk::dlssg::Mode::Lite {
        env.insert("NVXRT_GROUPS".to_owned(), "0".to_owned());
    }
    env
}

fn stamp(game: &GameDir, driver: &Driver, gpus: &[Gpu], settings: &Settings, decided: &Decided) -> Result<Stamp, Failure> {
    let mut hasher = blake3::Hasher::new();
    let mut field = |bytes: &[u8]| {
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    field(include_bytes!(concat!(env!("OUT_DIR"), "/shader_inputs")));
    field(jaxe_shader::SOURCE_HASH.as_bytes());
    field(&settings.rt_shadow_passes().shader_key());
    if decided.shadow_batch.is_on() {
        field(b"shadow_batch");
    }
    if let Some(sun) = crate::shadows::Preset::from_graphics(&settings.graphics).shader_key() {
        field(&sun);
    }
    let shaders = settings.display.fast_shaders;
    if shaders != FastShaders::Set(false)
        && let Some(hash) = jaxe_gpu::d3d12x::precompile::native_shader_hash(shaders == FastShaders::Auto)
    {
        if shaders == FastShaders::Auto {
            field(b"automatic_shaders");
        }
        field(hash.as_bytes());
    }
    for name in std::iter::once(SHADERS).chain(jaxe_gpu::d3d12x::precompile::EMBEDDED) {
        let path = game.path().join(name);
        let metadata = match std::fs::metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && name.ends_with(".dll") => continue,
            result => result.at(path.display())?,
        };
        let modified = metadata
            .modified()
            .at(path.display())?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        field(name.as_bytes());
        field(format!("{} {}", metadata.len(), modified.as_nanos()).as_bytes());
    }
    field(driver.identity(gpus).at("the Vulkan driver's library")?.as_bytes());
    for gpu in gpus {
        field(format!("{:#x} {} {}", gpu.vendor, gpu.device, gpu.revision).as_bytes());
    }
    for (key, value) in env(settings, driver, false, false) {
        if driver.family == Family::Nvidia && key == "__GL_SHADER_DISK_CACHE_PATH" {
            continue;
        }
        if driver.family == Family::Radv
            && (key == "MESA_SHADER_CACHE_DIR"
                || (key == "VK_DRIVER_FILES" && driver.icd.as_deref() == Some(&settings.paths.radv_icd())))
            && !settings.driver.env.keys().any(|name| name.as_str() == key)
        {
            continue;
        }
        if driver_variable(&key) && key != "MESA_SHADER_CACHE_MAX_SIZE" {
            field(format!("{key}={value}").as_bytes());
        }
    }
    if let Some(hash) = jaxe_gpu::d3d12x::precompile::roots_stamp(&settings.paths.cache) {
        field(hash.as_bytes());
    }
    Ok(Stamp { digest: hasher.finalize().to_hex().to_string(), nvidia: driver.family == crate::settings::Family::Nvidia })
}

impl Plan {
    pub fn inspect(
        settings: &Settings,
        file: &Path,
        driver: &Driver,
        bus: Option<&Bus>,
    ) -> Result<(GameDir, Vec<Note>), Vec<Failure>> {
        let mut problems = Vec::new();
        let game = GameDir::check(settings, file)
            .and_then(GameDir::runnable)
            .map_err(|failure| problems.push(failure))
            .ok();
        if let Some(problem) = driver.problem(settings) {
            problems.push(Failure::Driver(problem));
        }
        if settings.input.keyboard_mouse && let rico::settings::KeyBinds::File(path) = &settings.input.key_binds
            && let Err(why) = crate::settings::binding_file(path)
        {
            problems.push(Failure::Config(format!("input.key_binds: {why}")));
        }
        problems.extend(settings.display.conflicts().into_iter().map(|why| Failure::Config(why.to_owned())));
        if let Some(why) = settings.experiments.conflict() {
            problems.push(Failure::Config(why.to_owned()));
        }
        if settings.display.frame_generation == crate::settings::FrameGeneration::Fsr
            && settings.display.fidelityfx().preset().is_none()
        {
            tracing::warn!(
                upscaler = ?settings.display.upscaler,
                "display.frame_generation = \"fsr\" requires FSR, DLSS, or XeSS to supply depth and motion vectors; running with frame generation inactive"
            );
        }
        let Some((game, lacking)) = game else {
            return Err(problems);
        };
        if !problems.is_empty() {
            return Err(problems);
        }
        let mut notes = Vec::new();
        if !lacking.is_empty() {
            notes.push(Note::files(&game, &lacking));
        }
        if driver.icd.as_deref() == Some(settings.paths.radv_icd().as_path()) {
            use crate::setup::{Step, mesa};
            if let mesa::Installed::Broken { library } = mesa::Mesa::of(settings).installed() {
                let title = Step::Mesa.title();
                notes.push(Note::Graphics(Step::Mesa, format!("{title} needs {library}, which is gone from this system, and will be built again before launch")));
            } else if let Some(note) = mesa::stale(settings) {
                notes.push(Note::Mesa(note));
            }
        }
        for step in crate::setup::pending(settings) {
            notes.push(Note::Graphics(step, format!("{} will be installed before launch", step.title())));
        }
        if settings.display.hud && !super::driver::mangohud_layer() {
            notes.push(Note::Hud);
        }
        let user_bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|addr| !addr.is_empty())
            || std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|dir| Path::new(&dir).join("bus").exists());
        if !user_bus || !on_path("systemd-run") {
            notes.push(Note::Memory);
        }
        if let Some(bus) = bus
            && bus.rebar() == Some(false)
        {
            notes.push(Note::rebar(bus));
        }
        if driver.family == Family::Radv
            && let Some(mode) = super::driver::cpu_page_tables()
        {
            notes.push(Note::page_tables(mode));
        }
        notes.extend(controller_note());
        Ok((game, notes))
    }

    pub fn new(resolved: &Resolved) -> Result<Self, Vec<Failure>> {
        let gpus = super::driver::gpus();
        let driver = Driver::choose(&resolved.settings, &gpus);
        let bus = Bus::chosen(&gpus, resolved.settings.driver.gpu.map(|card| (card.vendor, card.device)));
        let (game, notes) = Self::inspect(&resolved.settings, &resolved.file, &driver, bus.as_ref())?;
        let settings = resolved.settings.clone();
        let recording_defaulted = matches!(resolved.origins.of("experiments.recording_threads"), Source::Default)
            && matches!(resolved.origins.of("experiments.recording_async_compute"), Source::Default);
        let retail_build = if recording_defaulted
            && (settings.experiments.recording_threads.0 != 5 || !settings.experiments.recording_async_compute)
        {
            game.is_retail_build()
        } else {
            true
        };
        let decided = Decided::at_launch(&Launch {
            settings: &settings,
            driver: &driver,
            gpus: &gpus,
            recording_defaulted,
            retail_build,
        });
        let exe = std::env::current_exe().at("this program's own file").map_err(|failure| vec![failure])?;
        let stamp = stamp(&game, &driver, &gpus, &settings, &decided).map_err(|failure| vec![failure])?;
        let scope = !notes.iter().any(|note| matches!(note, Note::Memory));
        let available = available_ram_mib();
        let title_room = crate::shared_memory::title_room_mib(&gpus, settings.driver.gpu, available);
        let memory_max_mib = budget(title_room, settings.run.keep_free.mib());
        let compile_memory_max_mib = budget(available, settings.run.compile_keep_free.mib());
        Ok(Self {
            settings,
            decided,
            exe,
            game,
            gpus,
            bus,
            driver,
            scope,
            memory_max_mib,
            compile_memory_max_mib,
            stamp,
            notes,
        })
    }

    pub fn title_env(&self) -> BTreeMap<String, String> {
        let mods = crate::mods_folder::has_enabled_mods(self.settings.title.mods.as_deref());
        let mut env = env(&self.settings, &self.driver, true, mods);
        env.extend(crate::vise::env());
        env
    }

    pub fn steps(&self) -> Steps {
        Steps {
            exe: self.exe.clone(),
            env: env(&self.settings, &self.driver, false, false),
            game: self.game.clone(),
            stamp: self.stamp.clone(),
            memory_mib: self.memory_max_mib,
            scoped: self.scope,
            settings: self.settings.clone(),
            decided: self.decided.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{budget, dlssg_env};
    use crate::settings::experiments::Decision;
    use crate::settings::{Decided, FrameGeneration, Settings};
    use jaxe_core::paths::Place;

    #[test]
    fn the_rule_path_is_one_shell_word_with_the_tilde_left_to_expand() {
        use super::shell_path;
        use std::path::Path;

        let home = Path::new("/home/me");
        for (rule, word) in [
            (
                "/home/me/.local/share/Jaxe/udev/70-dualsense.rules",
                "~/.local/share/Jaxe/udev/70-dualsense.rules",
            ),
            ("/home/me/my data/r.rules", "'/home/me/my data/r.rules'"),
            ("/home/me/it's/r.rules", r"'/home/me/it'\''s/r.rules'"),
            ("/home/me/a\"b/r.rules", "'/home/me/a\"b/r.rules'"),
            ("/home/me/$x;`y`&(z)*/r.rules", "'/home/me/$x;`y`&(z)*/r.rules'"),
            ("/data/Jaxe/udev/r.rules", "/data/Jaxe/udev/r.rules"),
            ("/data/Peng VIn/r.rules", "'/data/Peng VIn/r.rules'"),
            ("/home/meow/r.rules", "/home/meow/r.rules"),
        ] {
            assert_eq!(shell_path(Path::new(rule), home), word, "{rule}");
        }
    }

    #[test]
    fn moving_the_nvidia_cache_keeps_the_precompile_stamp() {
        use super::{Driver, Family, GAME_EXE, GameDir, SHADERS, env, stamp};

        let temp = tempfile::tempdir().unwrap();
        let game = GameDir(temp.path().to_owned());
        std::fs::write(game.path().join(SHADERS), []).unwrap();
        std::fs::write(game.path().join(GAME_EXE), []).unwrap();
        let driver = Driver { family: Family::Nvidia, icd: None, reason: String::new() };
        let mut settings = Settings::default();
        let plain = Decided::outside_a_run(&settings.experiments);
        settings.paths.cache = Place::new(temp.path().join("old"));
        let original = stamp(&game, &driver, &[], &settings, &plain).unwrap();

        settings.paths.cache = Place::new(temp.path().join("new"));
        let vars = env(&settings, &driver, false, false);
        assert_eq!(vars["__GL_SHADER_DISK_CACHE_PATH"], settings.paths.cache.join("nvidia").to_string_lossy());
        assert_eq!(stamp(&game, &driver, &[], &settings, &plain).unwrap(), original);

        settings.driver.env = toml::from_str(r#"__GL_SHADER_DISK_CACHE = "0""#).unwrap();
        assert_ne!(stamp(&game, &driver, &[], &settings, &plain).unwrap(), original);

        let radv = Driver { family: Family::Radv, ..driver };
        settings.driver.env.clear();
        let before = stamp(&game, &radv, &[], &settings, &plain).unwrap();
        settings.driver.env = toml::from_str(r#"__GL_SHADER_DISK_CACHE_PATH = "other""#).unwrap();
        assert_ne!(stamp(&game, &radv, &[], &settings, &plain).unwrap(), before);
    }

    #[test]
    fn enabling_shadow_batches_invalidates_the_plain_draw_precompile() {
        use super::{Driver, Family, GAME_EXE, GameDir, SHADERS, stamp};

        let temp = tempfile::tempdir().unwrap();
        let game = GameDir(temp.path().to_owned());
        std::fs::write(game.path().join(SHADERS), []).unwrap();
        std::fs::write(game.path().join(GAME_EXE), []).unwrap();
        let mut settings = Settings::default();
        settings.paths.cache = Place::new(temp.path());
        let driver = Driver { family: Family::Radv, icd: None, reason: String::new() };
        let mut decided = Decided::outside_a_run(&settings.experiments);
        decided.shadow_batch = Decision { on: Some(false), why: String::new() };
        let plain = stamp(&game, &driver, &[], &settings, &decided).unwrap();

        decided.shadow_batch = Decision { on: Some(true), why: String::new() };
        assert_ne!(stamp(&game, &driver, &[], &settings, &decided).unwrap(), plain);
    }

    #[test]
    fn each_sun_shadow_policy_with_hooks_has_its_own_precompile() {
        use super::{Driver, Family, GAME_EXE, GameDir, SHADERS, stamp};
        use jaxe_game::graphics_settings::Quality;

        let temp = tempfile::tempdir().unwrap();
        let game = GameDir(temp.path().to_owned());
        std::fs::write(game.path().join(SHADERS), []).unwrap();
        std::fs::write(game.path().join(GAME_EXE), []).unwrap();
        let mut settings = Settings::default();
        settings.paths.cache = Place::new(temp.path());
        let driver = Driver { family: Family::Radv, icd: None, reason: String::new() };
        let decided = Decided::outside_a_run(&settings.experiments);
        let mut seen = Vec::new();
        let policies = [
            (None, false),
            (None, true),
            (Some(Quality::High), false),
            (Some(Quality::Ultra), false),
            (Some(Quality::Ultra), true),
        ];
        for (quality, long) in policies {
            settings.graphics.sun_shadow_quality = quality;
            settings.graphics.shadow_long_shadows = Some(long);
            seen.push(stamp(&game, &driver, &[], &settings, &decided).unwrap());
        }
        settings.graphics.shadow_long_shadows = None;
        settings.graphics.sun_shadow_quality = Some(Quality::Medium);
        assert_eq!(stamp(&game, &driver, &[], &settings, &decided).unwrap(), seen[0], "a policy without hooks shares the stock stamp");
        let distinct: std::collections::HashSet<_> = seen.iter().map(|s| &s.digest).collect();
        assert_eq!(distinct.len(), seen.len(), "every policy with hooks needs its own precompile");
    }

    #[test]
    fn creating_a_roots_journal_keeps_the_stamp_but_truncating_it_invalidates_it() {
        use super::{Driver, Family, GAME_EXE, GameDir, SHADERS, stamp};

        let temp = tempfile::tempdir().unwrap();
        let game = GameDir(temp.path().to_owned());
        std::fs::write(game.path().join(SHADERS), []).unwrap();
        std::fs::write(game.path().join(GAME_EXE), []).unwrap();
        let mut settings = Settings::default();
        settings.paths.cache = Place::new(temp.path());
        let driver = Driver { family: Family::Radv, icd: None, reason: String::new() };
        let plain = Decided::outside_a_run(&settings.experiments);
        let current = || stamp(&game, &driver, &[], &settings, &plain).unwrap();
        let shaders = temp.path().join("shaders");
        std::fs::create_dir(&shaders).unwrap();
        let roots = shaders.join("native-roots.bin");

        let absent = current();
        std::fs::write(&roots, b"PVROOT01").unwrap();
        assert_eq!(current(), absent);
        std::fs::write(&roots, []).unwrap();
        assert_ne!(current(), absent);
    }

    #[test]
    fn frame_generation_uses_nvxrt_unless_the_selected_icd_has_native_nvx() {
        use super::{Driver, Family};
        use crate::settings::Vulkan;
        let temp = tempfile::tempdir().unwrap();
        let manifest = |lib: &str| {
            let path = temp.path().join(format!("{lib}.json"));
            std::fs::write(&path, serde_json::json!({"ICD": {"library_path": lib}}).to_string()).unwrap();
            path
        };
        let proprietary = manifest("libGLX_nvidia.so.0");
        let nvk = manifest("libvulkan_nouveau.so");
        let radv = manifest("libvulkan_radeon.so");
        let layer = Some("/deps/dlssg/nvxrt");
        for (family, icd, override_icd, mode, before, layer_path, groups) in [
            (Family::Nvidia, &proprietary, None, FrameGeneration::Full, None, None, None),
            (Family::Nvidia, &nvk, None, FrameGeneration::Full, None, layer, None),
            (Family::Nvidia, &proprietary, Some(&nvk), FrameGeneration::Full, None, layer, None),
            (Family::Nvidia, &nvk, Some(&proprietary), FrameGeneration::Full, None, None, None),
            (Family::Radv, &radv, None, FrameGeneration::Off, None, None, None),
            (Family::Radv, &radv, None, FrameGeneration::Lite, Some("/other"), Some("/deps/dlssg/nvxrt:/other"), Some("0")),
            (Family::Radv, &radv, None, FrameGeneration::Full, Some("/deps/dlssg/nvxrt:/other"), Some("/deps/dlssg/nvxrt:/other"), None),
        ] {
            let mut settings = Settings::default();
            settings.driver.vulkan = Vulkan::Manifest { family, icd: Place::new(icd) };
            if let Some(path) = override_icd {
                settings.driver.env = toml::from_str(&format!("VK_DRIVER_FILES = {path:?}")).unwrap();
            }
            settings.paths.deps = Place::new("/deps");
            settings.display.frame_generation = mode;
            let driver = Driver::choose(&settings, &[]);
            let env = dlssg_env(&settings, &driver, before.map(std::ffi::OsString::from));
            assert_eq!(env.get("VK_ADD_LAYER_PATH").map(String::as_str), layer_path, "{family:?} {icd:?} {override_icd:?} {mode:?}");
            assert_eq!(env.get("NVXRT_GROUPS").map(String::as_str), groups, "{family:?} {mode:?}");
        }

        let amd = Some(jaxe_gpu::settings::Card { vendor: crate::run::driver::AMD, device: 0x744c });
        let mixed = std::env::join_paths([&radv, &proprietary]).unwrap();
        let mixed = format!("VK_DRIVER_FILES = {mixed:?}");
        let add_radv = format!("VK_ADD_DRIVER_FILES = {radv:?}");
        for (gpu, overrides) in [(amd, mixed.as_str()), (None, &mixed), (amd, ""), (None, &add_radv)] {
            let mut settings = Settings::default();
            settings.driver.vulkan = Vulkan::Manifest { family: Family::Nvidia, icd: Place::new(&proprietary) };
            settings.driver.gpu = gpu;
            settings.driver.env = toml::from_str(overrides).unwrap();
            settings.paths.deps = Place::new("/deps");
            settings.display.frame_generation = FrameGeneration::Full;
            let driver = Driver::choose(&settings, &[]);
            let env = dlssg_env(&settings, &driver, None);
            assert_eq!(env.get("VK_ADD_LAYER_PATH").map(String::as_str), layer, "{gpu:?} {overrides}");
        }
    }

    #[test]
    fn a_compile_keeps_less_free_than_a_run() {
        let run = Settings::default().run;
        assert!(budget(26_000, run.compile_keep_free.mib()) > budget(26_000, run.keep_free.mib()));
    }

    #[test]
    fn a_budget_never_falls_under_2_gib() {
        assert_eq!(budget(4096, 8192), 2048);
        assert_eq!(budget(9000, 8192), 2048);
    }

    #[test]
    fn title_env_reserves_optional_static_tls_only_when_the_title_loads_a_mod() {
        use super::{Driver, Family, STEP_TUNABLES, TITLE_MODS_TUNABLES, TITLE_TUNABLES, env};

        let driver = Driver { family: Family::Radv, icd: None, reason: String::new() };
        let cases = [
            (false, false, STEP_TUNABLES),
            (false, true, STEP_TUNABLES),
            (true, false, TITLE_TUNABLES),
            (true, true, TITLE_MODS_TUNABLES),
        ];
        for (title, mods, expected) in cases {
            let vars = env(&Settings::default(), &driver, title, mods);
            assert_eq!(vars["GLIBC_TUNABLES"], expected, "title={title} mods={mods}");
        }
    }
}
