//! Where the user's files live: each from its environment variable, else
//! the default.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::policy::ensure_outside_repo;

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// The user's dump of the title (`JAXE_GAME_DIR`).
    pub game_dir: Option<PathBuf>,
    /// Root for all derived data (`JAXE_CACHE_DIR`). Always outside the
    /// repository.
    pub cache_dir: PathBuf,
    /// What titles write and must keep, persistent local storage
    /// (`JAXE_DATA_DIR`). Never inside the cache, which may be deleted at
    /// any time.
    pub data_dir: PathBuf,
}

impl Config {
    /// Loads configuration from the environment.
    pub fn load() -> Result<Self> {
        let env_path = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let cache_dir = env_path("JAXE_CACHE_DIR").map_or_else(|| default_dir("cache"), Ok)?;
        let data_dir = env_path("JAXE_DATA_DIR").map_or_else(|| default_dir("data"), Ok)?;
        Ok(Config {
            game_dir: env_path("JAXE_GAME_DIR"),
            cache_dir,
            data_dir,
        })
    }

    /// Returns `<cache>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn cache_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.cache_dir, sub)
    }

    /// Returns `<data>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn data_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.data_dir, sub)
    }
}

fn subdir(root: &Path, sub: &str) -> Result<PathBuf> {
    let dir = root.join(sub);
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

/// `%LOCALAPPDATA%/jaxe/<name>` (elsewhere the XDG or home cache).
fn default_dir(name: &str) -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .context("cannot determine a user directory; set JAXE_CACHE_DIR and JAXE_DATA_DIR")?;
    Ok(base.join("jaxe").join(name))
}

/// Next-start choice for the title's recording threads. Separate from shader preloading.
static CHOICE: std::sync::OnceLock<std::sync::atomic::AtomicUsize> = std::sync::OnceLock::new();
pub fn recording_choice() -> Option<usize> {
    let value = CHOICE
        .get_or_init(|| std::sync::atomic::AtomicUsize::new(read_recording_choice().unwrap_or(0)));
    let n = value.load(std::sync::atomic::Ordering::Relaxed);
    (n != 0).then_some(n)
}
fn read_recording_choice() -> Option<usize> {
    let s = std::fs::read_to_string(Config::load().ok()?.data_dir.join("recording-workers.txt"))
        .ok()?;
    s.trim()
        .parse::<usize>()
        .ok()
        .filter(|n| (5..=8).contains(n))
}

pub fn next_recording_choice() -> Result<()> {
    let n = match recording_choice() {
        Some(n @ 5..=7) => n + 1,
        Some(_) => 0,
        None => 5,
    };
    save_recording_choice(n)
}

pub fn reset_recording_choice() -> Result<()> {
    if recording_choice().is_some() {
        save_recording_choice(0)?;
    }
    Ok(())
}

fn save_recording_choice(n: usize) -> Result<()> {
    let root = Config::load()?.data_dir;
    std::fs::create_dir_all(&root)?;
    std::fs::write(root.join("recording-workers.txt"), n.to_string())?;
    CHOICE
        .get()
        .unwrap()
        .store(n, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// Independent next-start setting for the host's list translators.
static TRANSLATORS: std::sync::OnceLock<std::sync::atomic::AtomicUsize> =
    std::sync::OnceLock::new();
fn translators() -> &'static std::sync::atomic::AtomicUsize {
    TRANSLATORS.get_or_init(|| std::sync::atomic::AtomicUsize::new(read_translators().unwrap_or(0)))
}

pub fn translation_choice() -> Option<usize> {
    let n = translators().load(std::sync::atomic::Ordering::Relaxed);
    (n != 0).then_some(n)
}

fn read_translators() -> Option<usize> {
    let path = Config::load()
        .ok()?
        .data_dir
        .join("translation-workers.txt");
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse()
        .ok()
        .filter(|n| (1..=32).contains(n))
}

pub fn save_translation_choice(n: usize) -> Result<()> {
    anyhow::ensure!(n <= 32, "invalid translation pool size");
    let dir = Config::load()?.data_dir;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("translation-workers.txt"), n.to_string())?;
    translators().store(n, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// Frame scheduling, streaming and inspection are available on a normal launch.
/// Explicit overrides are local to the individual feature. Unknown values fail closed.
pub fn frame_feature(key: &str) -> bool {
    parse_frame_feature(std::env::var_os(key).as_deref())
}

fn parse_frame_feature(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_none_or(|raw| {
        let v = raw.to_str().unwrap_or_default().trim();
        v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on")
    })
}

#[test]
fn frame_features_start_enabled_and_respect_rollback() {
    assert!(parse_frame_feature(None));
    for v in ["1", "on ", "True"] {
        assert!(parse_frame_feature(Some(v.as_ref())));
    }
    for v in ["0 ", "OFF", "false", "", "invalid"] {
        assert!(!parse_frame_feature(Some(v.as_ref())));
    }
}

/// Streaming features start enabled. A per-feature choice overrides the
/// group, and an unrecognized explicit value keeps the feature disabled.
pub fn stream_option(key: &str) -> bool {
    stream_choice(
        std::env::var_os(key).as_deref(),
        std::env::var_os("JAXE_STREAM_WORK").as_deref(),
    )
}

fn stream_choice(local: Option<&std::ffi::OsStr>, group: Option<&std::ffi::OsStr>) -> bool {
    local.or(group).is_none_or(|v| v == "1")
}

#[test]
fn streaming_defaults_on_and_individual_choices_override_the_group() {
    let on = Some(std::ffi::OsStr::new("1"));
    let off = Some(std::ffi::OsStr::new("0"));
    assert!(stream_choice(None, None));
    assert!(stream_choice(None, on));
    assert!(!stream_choice(None, off));
    assert!(stream_choice(on, off));
    assert!(!stream_choice(off, on));
    assert!(!stream_choice(Some("invalid".as_ref()), on));
}

/// Travel settings default on. Keep the selection fixed across
/// prewarming and play. Unknown names never enable a feature.
#[derive(Debug, PartialEq, Eq)]
pub struct Driving {
    pub detail: bool,
    pub barriers: bool,
    pub blas: bool,
    pub history: bool,
    pub reads: bool,
    pub radeon: bool,
    pub trees: bool,
    pub predict: bool,
    pub memory: bool,
}

impl Driving {
    fn parse(value: Option<&str>) -> Self {
        let value = value.unwrap_or("all").trim();
        let has = |name| {
            matches!(value, "1" | "all" | "auto") || value.split(',').any(|s| s.trim() == name)
        };
        Self {
            detail: has("detail"),
            barriers: has("barriers"),
            blas: has("blas"),
            history: has("history"),
            reads: has("reads"),
            radeon: has("radeon"),
            trees: has("trees"),
            predict: has("predict"),
            memory: has("memory"),
        }
    }
}

pub fn driving() -> &'static Driving {
    static OPTIONS: std::sync::OnceLock<Driving> = std::sync::OnceLock::new();
    OPTIONS.get_or_init(|| Driving::parse(std::env::var("JAXE_DRIVING_TRIALS").ok().as_deref()))
}

#[test]
fn driving_trials_require_whole_names() {
    let names = "detail,barriers,blas,history,reads,radeon,trees,predict,memory";
    let all = Driving::parse(Some(names));
    for setting in [None, Some("1"), Some("all"), Some("auto")] {
        assert_eq!(Driving::parse(setting), all);
    }
    for s in ["", "0", "small", "details"] {
        let off = Driving::parse(Some(s));
        assert!(!off.detail && !off.barriers && !off.blas && !off.history && !off.reads);
        assert!(!off.radeon && !off.trees && !off.predict && !off.memory);
    }
    let trial = Driving::parse(Some("detail, reads"));
    assert!(trial.detail && trial.reads && !trial.trees);
}

/// Optional minimum address space reservation for the main title thread
/// and title-created threads. This is not a request to commit the stack.
pub fn title_stack_reserve() -> Option<usize> {
    static FLOOR: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *FLOOR.get_or_init(|| {
        let mib = std::env::var("JAXE_TITLE_STACK_MIB").ok()?.trim().parse::<usize>().ok()?;
        (2..=16).contains(&mib).then(|| mib << 20)
    })
}
