//! Small, local records for the Quick page. No account data or controller state.
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use serde_json::Value;
struct Session {
    root: PathBuf,
    started: Instant,
    previous: u64,
    bench: bool,
    routes: Vec<(String, String)>,
}
static SESSION: OnceLock<Session> = OnceLock::new();
static WRITE: Mutex<()> = Mutex::new(());

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn load(root: &Path, name: &str) -> String {
    let p = root.join(name);
    if p.metadata().is_ok_and(|m| m.len() <= 256 * 1024) {
        std::fs::read_to_string(p).unwrap_or_default()
    } else {
        String::new()
    }
}
// Snapshot only validated waypoint data. Never follow a filename from the
// queue or let directory edits move a live menu selection to another file.
fn saved_routes(root: &Path) -> Vec<(String, String)> {
    use std::{fs, io::Read};
    let Ok(entries) = fs::read_dir(root.join("routes")) else { return vec![] };
    let mut files: Vec<_> = entries.take(256).flatten().filter_map(|entry| {
        let path = entry.path();
        if path.extension()?.to_str()? != "txt" || !entry.file_type().ok()?.is_file() {
            return None;
        }
        let name = path.file_stem()?.to_str()?.to_owned();
        if name.chars().count() > 26 || name.chars().any(char::is_control) {
            return None;
        }
        Some((name, path))
    }).collect();
    files.sort();
    files.into_iter().filter_map(|(name, path)| {
        let mut bytes = String::new();
        fs::File::open(path).ok()?.take(65537).read_to_string(&mut bytes).ok()?;
        if bytes.len() > 65536 { return None; }
        let points = crate::benchfly::street_points(bytes.trim_start_matches('\u{feff}'))?;
        let mut value = String::from("street\n");
        for [x, y, z] in points {
            value.push_str(&format!("{x} {y} {z}\n"));
        }
        crate::benchfly::queued_route(&value)?;
        Some((name, value))
    }).take(16).collect()
}

pub(crate) fn start(path: &Path) {
    let Some(parent) = path.parent() else { return };
    let root =
        std::env::var_os("JAXE_HISTORY_DIR").map_or_else(|| parent.join("history"), PathBuf::from);
    let bench = std::env::var("JAXE_DRIVE_BENCH").as_deref() == Ok("1");
    let previous = load(&root, "playtime.txt")
        .trim()
        .parse()
        .unwrap_or_default();
    if std::fs::create_dir_all(&root).is_err()
        || SESSION
            .set(Session {
                routes: if bench { vec![] } else { saved_routes(&root) },
                root,
                started: Instant::now(),
                previous,
                bench,
            })
            .is_err()
    {
        return;
    }
    if !bench {
        let _ = std::thread::Builder::new()
            .name("jaxe-playtime".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(30));
                    flush();
                }
            });
    }
}
pub(crate) fn flush() {
    if let Some(s) = SESSION.get().filter(|s| !s.bench) {
        let _lock = WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let seconds = s.previous.saturating_add(s.started.elapsed().as_secs());
        if let Err(e) = super::save(&s.root.join("playtime.txt"), &seconds.to_string()) {
            tracing::warn!("playtime: {e}");
        }
    }
}
pub(crate) fn endpoint(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .unwrap_or_default()
        .strip_prefix("https://achievements.xboxlive.com/users/")
        .is_some_and(|s| s.contains("/achievements/") && s.ends_with("/update"))
}
fn unlocked(bytes: &[u8]) -> Vec<String> {
    let Ok(data) = serde_json::from_slice::<Value>(bytes) else {
        return vec![];
    };
    data["achievements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let number = |v: &Value| v.as_u64().or_else(|| v.as_str()?.parse::<u64>().ok());
            if number(&a["percentComplete"]) != Some(100) {
                return None;
            }
            Some(number(&a["id"])?.to_string())
        })
        .collect()
}
pub(crate) fn achievements(bytes: &[u8]) {
    let Some(s) = SESSION.get().filter(|s| !s.bench) else {
        return;
    };
    let ids = unlocked(bytes);
    if ids.is_empty() {
        return;
    }
    let _lock = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut history = load(&s.root, "unlocks.txt");
    let before = history.len();
    for id in ids {
        if history.len() < 250_000
            && !history
                .lines()
                .any(|line| line.split_ascii_whitespace().nth(1) == Some(id.as_str()))
        {
            history.push_str(&format!("{} {id}\n", now()));
        }
    }
    if before != history.len()
        && let Err(e) = super::save(&s.root.join("unlocks.txt"), &history)
    {
        tracing::warn!("unlock history: {e}");
    }
}
pub(crate) fn result(frames: u64, seconds: f64, meters: f64, custom: bool) {
    if let Some(s) = SESSION.get()
        && seconds > 0.0
        && frames > 0
    {
        let _lock = WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let mut lines = format!(
            "{} {:.1} FPS / {:.0} m{}\n",
            now(),
            frames as f64 / seconds,
            meters,
            if custom { " *" } else { "" }
        );
        for line in load(&s.root, "runs.txt").lines().take(31) {
            lines.push_str(line);
            lines.push('\n');
        }
        if let Err(e) = super::save(&s.root.join("runs.txt"), &lines) {
            tracing::warn!("run history: {e}");
        }
    }
}
// Display, retention and replay must index the same valid, playable entries.
fn scenes(contents: &str) -> impl Iterator<Item = (u64, &str, [f32; 3])> {
    contents
        .lines()
        .filter_map(|line| {
            let (stamp, xyz) = line.split_once(' ')?;
            Some((stamp.parse().ok()?, xyz, crate::benchfly::scene(xyz)?[0]))
        })
        .take(16)
}

pub(crate) fn bookmark() -> bool {
    let Some(s) = SESSION.get().filter(|s| !s.bench) else {
        return false;
    };
    let Some(point) = crate::benchfly::position() else {
        return false;
    };
    let _lock = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut lines = format!("{} {} {} {}\n", now(), point[0], point[1], point[2]);
    if scenes(&lines).next().is_none() {
        return false;
    }
    for (stamp, xyz, _) in scenes(&load(&s.root, "scenes.txt")).take(15) {
        lines.push_str(&format!("{stamp} {xyz}\n"));
    }
    super::save(&s.root.join("scenes.txt"), &lines).is_ok()
}
pub(crate) fn replay(index: usize) -> bool {
    let Some(s) = SESSION.get().filter(|s| !s.bench) else {
        return false;
    };
    let _lock = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let contents = load(&s.root, "scenes.txt");
    let Some((_, xyz, _)) = scenes(&contents).nth(index) else {
        return false;
    };
    super::save(&s.root.join("next-route.txt"), xyz).is_ok()
}
pub(super) fn can_pick(index: usize) -> bool {
    SESSION.get().is_some_and(|s| !s.bench && index < scene_count() + 2 + s.routes.len())
}

pub(super) fn pick(index: usize) -> bool {
    let count = scene_count();
    if index < count {
        return replay(index);
    }
    let Some(s) = SESSION.get().filter(|s| !s.bench) else { return false };
    let value = match index - count {
        0 => "loop-forward",
        1 => "loop-reverse",
        i => match s.routes.get(i - 2) {
            Some((_, points)) => points.as_str(),
            None => return false,
        },
    };
    let _lock = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    super::save(&s.root.join("next-route.txt"), value).is_ok()
}
fn duration(t: u64) -> String {
    format!("{}h {:02}m", t / 3600, t / 60 % 60)
}
pub(super) fn rows() -> Vec<(String, String)> {
    let Some(s) = SESSION.get() else {
        return vec![];
    };
    let text = jaxe_core::i18n::text;
    let elapsed = s.started.elapsed().as_secs();
    let mut rows = vec![(
        text("quick.time").into(),
        format!(
            "{} / {}",
            duration(elapsed),
            duration(s.previous.saturating_add(elapsed))
        ),
    )];
    let row = |key: &str, epoch: u64, value: String| {
        let age = now().saturating_sub(epoch);
        (format!("{} · {}d {}h", text(key), age / 86400, age / 3600 % 24), value)
    };
    for (stamp, _, [x, y, z]) in scenes(&load(&s.root, "scenes.txt")) {
        rows.push(row("quick.replay", stamp, format!("{x:.0}, {y:.0}, {z:.0}")));
    }
    if !s.bench {
        rows.push((text("quick.full_route").into(), "→".into()));
        rows.push((text("quick.full_route").into(), "←".into()));
        rows.extend(s.routes.iter().map(|(name, _)| (text("quick.custom_route").into(), name.clone())));
    }
    let mut add_row = |key, epoch, value| rows.push(row(key, epoch, value));
    for (name, key) in [("runs", "quick.run"), ("unlocks", "quick.unlock")] {
        let contents = load(&s.root, &format!("{name}.txt"));
        let mut add = |line: &str| {
            if let Some((stamp, body)) = line.split_once(' ')
                && let Ok(epoch) = stamp.parse::<u64>()
            {
                let value = body.chars().filter(|c| !c.is_control()).take(26).collect();
                add_row(key, epoch, value);
            }
        };
        if name == "unlocks" {
            contents.lines().rev().take(2048).for_each(add);
        } else {
            contents.lines().take(32).for_each(&mut add);
        }
    }
    rows
}
pub(super) fn scene_count() -> usize {
    SESSION
        .get()
        .map_or(0, |s| scenes(&load(&s.root, "scenes.txt")).count())
}

#[test]
fn achievements_require_full_progress_and_local_numeric_id() {
    assert!(endpoint(
        "https://achievements.xboxlive.com/users/local/achievements/a/update"
    ));
    assert!(!endpoint(
        "https://example.com/users/local/achievements/a/update"
    ));
    assert_eq!(unlocked(br#"{"achievements":[{"id":"7","percentComplete":100},{"id":"8","percentComplete":50},{"id":"-","percentComplete":100}]}"#),["7"]);
    assert!(endpoint(
        "https://achievements.xboxlive.com/users/local/achievements/a/update?v=1"
    ));
    assert_eq!(
        unlocked(br#"{"achievements":[{"id":11,"percentComplete":"100"}]}"#),
        ["11"]
    );
    assert!(unlocked(b"{").is_empty());
}

#[test]
fn persisted_activity_is_per_directory_and_ignores_duplicate_updates() {
    // A child owns the process-wide session. No other test or user history can be touched.
    const CHILD: &str = "JAXE_TEST_ACTIVITY_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","settings::activity::persisted_activity_is_per_directory_and_ignores_duplicate_updates"])
            .env(CHILD,"1").status().unwrap();
        assert!(status.success());
        return;
    }
    let root = std::env::temp_dir().join(format!("jaxe-activity-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let routes = root.join("routes");
    std::fs::create_dir(&routes).unwrap();
    std::fs::write(routes.join("Lake.txt"), "\u{feff}#route\n1 2 3\n4 5 6\n7 8 9").unwrap();
    std::fs::write(routes.join("Invalid.txt"), "NaN 2 3\n4 5 6\n7 8 9").unwrap();
    std::fs::write(routes.join("Large.txt"), "#".repeat(65537)).unwrap();
    assert!(
        SESSION
            .set(Session {
                root: root.clone(),
                started: Instant::now(),
                previous: 3600,
                routes: saved_routes(&root),
                bench: false
            })
            .is_ok()
    );
    let event =
        br#"{"achievements":[{"id":"7","percentComplete":100},{"id":8,"percentComplete":34}]}"#;
    achievements(event);
    achievements(event);
    assert_eq!(load(&root, "unlocks.txt").lines().count(), 1);
    result(120, 2., 200., false);
    assert!(rows().iter().any(|(_, v)| v.contains("60.0 FPS")));
    std::fs::write(root.join("scenes.txt"), "1 5 6 7\n").unwrap();
    assert!(replay(0));
    assert!(!replay(1));
    assert_eq!(load(&root, "next-route.txt"), "5 6 7");
    let damaged = "bad 9 8 7\n2 4 5 6\n3 1 bad 4\n4 NaN 2 3\n5 7 8 9\n";
    std::fs::write(root.join("scenes.txt"), damaged).unwrap();
    assert_eq!(rows()[1].1, "4, 5, 6");
    assert!(replay(0));
    assert_eq!(load(&root, "next-route.txt"), "4 5 6");
    assert_eq!(scene_count(), 2);
    assert_eq!(rows()[2].1, "7, 8, 9");
    assert!(replay(1));
    assert!(!replay(2));
    assert_eq!(load(&root, "next-route.txt"), "7 8 9");
    std::fs::write(root.join("scenes.txt"), damaged.repeat(10)).unwrap();
    assert_eq!(scene_count(), 16);
    assert!(replay(15));
    assert!(!replay(16));
    let read = || crate::benchfly::queued_route(&load(&root, "next-route.txt")).unwrap();
    assert!(pick(16));
    let forward = read();
    assert!(pick(17));
    let reverse = read();
    assert_eq!(reverse[0], forward[0]);
    assert_eq!(reverse[1], *forward.last().unwrap());
    assert_eq!(reverse.len(), forward.len());
    assert_eq!(rows()[19].1, "Lake");
    std::fs::remove_file(routes.join("Lake.txt")).unwrap();
    assert!(can_pick(18) && pick(18));
    assert_eq!(read(), vec![[1., 2., 3.], [4., 5., 6.], [7., 8., 9.]]);
    assert!(!can_pick(19) && !pick(19));
    assert!(rows()[20].1.contains("60.0 FPS"));
    flush();
    assert!(load(&root, "playtime.txt").parse::<u64>().unwrap() >= 3600);
    std::fs::remove_dir_all(root).unwrap();
}
