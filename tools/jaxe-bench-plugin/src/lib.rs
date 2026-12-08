//! A menyoo-dx12 plugin (menyooStuff\plugins\jaxe_bench.dll) for jaxe's bench
//! driver (bench\run_bench.py): it runs the bench script with no menu and no
//! keys, so a bench needs no focus.
//!
//! Every quarter second (on menyoo's main-thread tick) it looks for
//! `logs\bench-go.txt` under the working folder (jaxe's install folder). Its
//! first line names a menyoo script (`.ms`). The file is removed, the script
//! read, `logs\bench-started.txt` written (the Unix time in ms, when its first
//! step ran), the steps run, and `logs\bench-done.txt` written at the end.
//! What happens goes to `logs\bench-plugin.log`.
//!
//! The script language is menyoo's own (its Scripts & Macros runner, 3.1.0),
//! for the commands its plugin interface offers: `notify`, `wait`/`sleep`
//! (real time, 10 to 60000 ms), `teleport`/`tp x y z`, `set_weather id
//! [on|lock_on]`, `set_time h m [s]` (or `h:m[:s]`), `set_time_scale`,
//! `repeat N` .. `end`. `god_mode` and `never_wanted` are not in that
//! interface: the bench sets them with menyoo's startup preset; other
//! commands are skipped. Each is said once in the log.
//!
//! The interface (menyoo-plugin-sdk, API version 2) is written out below from
//! its published layout; nothing of menyoo's is linked.

use std::ffi::{c_char, CString};
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// menyoo-plugin-sdk `MenyooPluginInfo`.
#[repr(C)]
pub struct Info {
    api_version: u32,
    name: *const c_char,
    version: *const c_char,
    author: *const c_char,
    description: *const c_char,
}

type Unused = usize;

/// menyoo-plugin-sdk `MenyooPluginApi` (v1 fields, then the v2 ones). Only
/// the entries used are typed; the rest keep their places as pointers.
#[repr(C)]
pub struct Api {
    api_version: u32,
    struct_size: u32,
    log: extern "C" fn(level: u32, msg: *const c_char),
    notify: extern "C" fn(title: *const c_char, subtitle: *const c_char, body: *const c_char),
    game_base: Unused,
    lookup_rva: Unused,
    safe_read: Unused,
    safe_write: Unused,
    local_ped: Unused,
    current_vehicle: Unused,
    get_player_pos: Unused,
    teleport_player: extern "C" fn(x: f32, y: f32, z: f32) -> bool,
    register_submenu: Unused,
    add_action: Unused,
    add_toggle: Unused,
    add_slider: Unused,
    // v2
    register_child_submenu: Unused,
    spawn_vehicle: Unused,
    spawn_ped: Unused,
    give_item: Unused,
    equip_wardrobe_item: Unused,
    set_weather: extern "C" fn(weather_id: i32, lock: bool) -> bool,
    set_time: extern "C" fn(hour: i32, minute: i32, second: i32) -> bool,
    set_time_scale: extern "C" fn(scale: f32) -> bool,
    draw_overlay_rect: Unused,
    draw_overlay_text: Unused,
}

static API: AtomicPtr<Api> = AtomicPtr::new(std::ptr::null_mut());

fn api() -> Option<&'static Api> {
    // SAFETY: menyoo's table is a static that outlives the plugin.
    unsafe { API.load(Ordering::Acquire).as_ref() }
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Notify(String, String),
    Wait(u64),
    Teleport([f32; 3]),
    Weather(i32, bool),
    Time(i32, i32, i32),
    TimeScale(f32),
    Skip(String),
}

const LOGS: &str = "logs";

fn log_path() -> PathBuf {
    Path::new(LOGS).join("bench-plugin.log")
}

fn unix_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

fn say(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path()) {
        let _ = writeln!(f, "{} {msg}", unix_ms());
    }
    if let Some(api) = api() {
        if let Ok(c) = CString::new(format!("jaxe bench: {msg}")) {
            (api.log)(0, c.as_ptr());
        }
    }
}

/// Written whole (a temporary file renamed), so a reader never sees half.
fn write_file(name: &str, text: &str) {
    let path = Path::new(LOGS).join(name);
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn parse(text: &str) -> Result<Vec<Step>, String> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let mut out = Vec::new();
    expand(&lines, &mut out, 0)?;
    Ok(out)
}

fn expand(lines: &[&str], out: &mut Vec<Step>, depth: usize) -> Result<(), String> {
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let (cmd, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        let cmd = cmd.to_ascii_lowercase();
        let nums = |n: usize| -> Result<Vec<f32>, String> {
            let v: Vec<f32> = rest
                .split(|c: char| c.is_whitespace() || c == ',' || c == ':')
                .filter(|w| !w.is_empty())
                .take(n)
                .map(|w| w.parse::<f32>().map_err(|_| format!("`{line}`: `{w}` is no number")))
                .collect::<Result<_, _>>()?;
            Ok(v)
        };
        match cmd.as_str() {
            "notify" => {
                let (t, b) = rest.split_once('|').unwrap_or(("jaxe bench", rest));
                out.push(Step::Notify(t.trim().to_owned(), b.trim().to_owned()));
            }
            "wait" | "sleep" => {
                let v = nums(1)?;
                let ms = v.first().copied().ok_or(format!("`{line}`: no time"))?;
                out.push(Step::Wait((ms as u64).clamp(10, 60_000)));
            }
            "teleport" | "tp" => {
                let v = nums(3)?;
                if v.len() != 3 || v.iter().any(|x| !x.is_finite() || x.abs() >= 100_000.0) {
                    return Err(format!("`{line}`: teleport needs x y z"));
                }
                out.push(Step::Teleport([v[0], v[1], v[2]]));
            }
            "set_weather" => {
                let mut words = rest.split_whitespace();
                let id = words
                    .next()
                    .and_then(|w| w.parse::<i32>().ok())
                    .ok_or(format!("`{line}`: no weather id"))?;
                let lock = words
                    .next()
                    .is_some_and(|w| matches!(w.to_ascii_lowercase().as_str(), "on" | "lock" | "lock_on" | "true" | "1"));
                out.push(Step::Weather(id, lock));
            }
            "set_time" => {
                let v = nums(3)?;
                if v.len() < 2 {
                    return Err(format!("`{line}`: set_time needs hour and minute"));
                }
                out.push(Step::Time(v[0] as i32, v[1] as i32, v.get(2).copied().unwrap_or(0.0) as i32));
            }
            "set_time_scale" => {
                let v = nums(1)?;
                out.push(Step::TimeScale(v.first().copied().unwrap_or(1.0).clamp(0.1, 2.0)));
            }
            "repeat" => {
                let n = rest.parse::<usize>().map_err(|_| format!("`{line}`: no count"))?.min(100);
                let start = i;
                let mut level = 1;
                while i < lines.len() && level > 0 {
                    let w = lines[i].to_ascii_lowercase();
                    if w.starts_with("repeat ") {
                        level += 1;
                    } else if w == "end" {
                        level -= 1;
                    }
                    i += 1;
                }
                if level > 0 {
                    return Err(format!("`{line}`: no `end`"));
                }
                if depth >= 8 {
                    return Err("repeat blocks nested more than 8 deep".into());
                }
                for _ in 0..n {
                    expand(&lines[start..i - 1], out, depth + 1)?;
                }
            }
            "end" => return Err("`end` without `repeat`".into()),
            _ => out.push(Step::Skip(line.to_owned())),
        }
        if out.len() > 4096 {
            return Err("more than 4096 steps".into());
        }
    }
    Ok(())
}

struct Run {
    steps: Vec<Step>,
    next: usize,
    resume: Option<Instant>,
}

struct State {
    looked: Option<Instant>,
    run: Option<Run>,
    said_skips: Vec<String>,
}

static STATE: Mutex<State> = Mutex::new(State { looked: None, run: None, said_skips: Vec::new() });

const LOOK_EVERY: Duration = Duration::from_millis(250);

fn tick() {
    let Ok(mut state) = STATE.try_lock() else { return };
    let now = Instant::now();
    if state.run.is_none() {
        if state.looked.is_some_and(|at| now.duration_since(at) < LOOK_EVERY) {
            return;
        }
        state.looked = Some(now);
        let go = Path::new(LOGS).join("bench-go.txt");
        let Ok(text) = std::fs::read_to_string(&go) else { return };
        let _ = std::fs::remove_file(&go);
        let script = text.lines().next().unwrap_or_default().trim().to_owned();
        match std::fs::read_to_string(&script).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
            Ok(steps) => {
                say(&format!("running {script}: {} steps", steps.len()));
                let _ = std::fs::remove_file(Path::new(LOGS).join("bench-done.txt"));
                write_file("bench-started.txt", &unix_ms().to_string());
                state.run = Some(Run { steps, next: 0, resume: None });
            }
            Err(e) => {
                say(&format!("not run: {script}: {e}"));
                write_file("bench-done.txt", &format!("error {e}"));
                return;
            }
        }
    }
    let Some(api) = api() else { return };
    let State { run, said_skips, .. } = &mut *state;
    let Some(r) = run.as_mut() else { return };
    if r.resume.is_some_and(|at| now < at) {
        return;
    }
    r.resume = None;
    while r.next < r.steps.len() {
        let step = r.steps[r.next].clone();
        r.next += 1;
        match step {
            Step::Wait(ms) => {
                r.resume = Some(now + Duration::from_millis(ms));
                return;
            }
            Step::Notify(t, b) => {
                let (t, s, b) = (cstr(&t), cstr(""), cstr(&b));
                (api.notify)(t.as_ptr(), s.as_ptr(), b.as_ptr());
            }
            Step::Teleport([x, y, z]) => {
                let ok = (api.teleport_player)(x, y, z);
                say(&format!("teleport {x} {y} {z}: {}", if ok { "sent" } else { "REFUSED" }));
            }
            Step::Weather(id, lock) => {
                let ok = (api.set_weather)(id, lock);
                say(&format!("weather {id} lock {lock}: {}", if ok { "sent" } else { "REFUSED" }));
            }
            Step::Time(h, m, s) => {
                let ok = (api.set_time)(h, m, s);
                say(&format!("time {h}:{m:02}:{s:02}: {}", if ok { "sent" } else { "REFUSED" }));
            }
            Step::TimeScale(v) => {
                let ok = (api.set_time_scale)(v);
                say(&format!("time scale {v}: {}", if ok { "sent" } else { "REFUSED" }));
            }
            Step::Skip(line) => {
                if !said_skips.contains(&line) {
                    say(&format!("skipped (not in menyoo's plugin interface): {line}"));
                    said_skips.push(line);
                }
            }
        }
    }
    say("done");
    write_file("bench-done.txt", &unix_ms().to_string());
    *run = None;
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', " ")).unwrap_or_default()
}

/// # Safety
/// Called by menyoo with its static function table and an info block to fill.
#[no_mangle]
pub unsafe extern "C" fn menyoo_plugin_init(api: *const Api, info: *mut Info) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: menyoo's pointers, valid during the call (the table for good).
        let Some(table) = (unsafe { api.as_ref() }) else { return 1 };
        let need = std::mem::size_of::<Api>() as u32;
        if table.api_version < 2 || table.struct_size < need {
            return 2;
        }
        API.store(api as *mut Api, Ordering::Release);
        if let Some(info) = unsafe { info.as_mut() } {
            info.api_version = 2;
            info.name = c"jaxe bench".as_ptr();
            info.version = c"0.1.0".as_ptr();
            info.author = c"jaxe local".as_ptr();
            info.description = c"Runs jaxe's bench script when bench\\run_bench.py asks (logs\\bench-go.txt)".as_ptr();
        }
        let _ = std::fs::create_dir_all(LOGS);
        say("loaded; waiting for logs\\bench-go.txt");
        0
    }))
    .unwrap_or(3)
}

#[no_mangle]
pub extern "C" fn menyoo_plugin_tick() {
    let _ = catch_unwind(tick);
}

#[no_mangle]
pub extern "C" fn menyoo_plugin_shutdown() {
    let _ = catch_unwind(|| say("unloaded"));
    API.store(std::ptr::null_mut(), Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_bench_script() {
        let text = "notify jaxe bench | starting\ngod_mode on\nset_time 12 0\nset_weather 1 on\nwait 3000\n\
                    # segment: a\nteleport -799.0 -419.0 161.0\n# spin: 0.5\nwait 30000\nrepeat 2\n  tp 1,2,3\n  sleep 5\nend\n";
        let steps = parse(text).unwrap();
        assert_eq!(
            steps,
            vec![
                Step::Notify("jaxe bench".into(), "starting".into()),
                Step::Skip("god_mode on".into()),
                Step::Time(12, 0, 0),
                Step::Weather(1, true),
                Step::Wait(3000),
                Step::Teleport([-799.0, -419.0, 161.0]),
                Step::Wait(30000),
                Step::Teleport([1.0, 2.0, 3.0]),
                Step::Wait(10),
                Step::Teleport([1.0, 2.0, 3.0]),
                Step::Wait(10),
            ]
        );
        assert!(parse("teleport 1 2").is_err());
        assert!(parse("repeat 2\nwait 10\n").is_err());
    }

    #[test]
    fn api_layout_matches_the_sdk() {
        // 2 u32 + 24 pointers, as menyoo-plugin-sdk's MenyooPluginApi (v1: 14 pointers).
        assert_eq!(std::mem::size_of::<Api>(), 8 + 24 * 8);
        assert_eq!(std::mem::offset_of!(Api, teleport_player), 8 + 9 * 8);
        assert_eq!(std::mem::offset_of!(Api, set_weather), 8 + 19 * 8);
    }
}
