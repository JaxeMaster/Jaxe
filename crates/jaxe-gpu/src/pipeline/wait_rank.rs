//! Optional next-launch ordering. Only foreground graphics waits count.
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

const FILE: &str = "graphics-waits-v1.txt";
const LIMIT: usize = 128;
type Scores = BTreeMap<String, u64>;
static FRESH: Mutex<Scores> = Mutex::new(Scores::new());

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_PREWARM_WAITS").as_deref() != Ok("0"))
}

fn insert(scores: &mut Scores, key: &str, us: u64) {
    if us < 1_000 || key.len() != 32 || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
        return;
    }
    let peak = scores.entry(key.to_owned()).or_default();
    *peak = (*peak).max(us);
    if scores.len() > LIMIT {
        let smallest = scores
            .iter()
            .min_by_key(|(_, value)| **value)
            .unwrap()
            .0
            .clone();
        scores.remove(&smallest);
    }
}

pub(super) fn note(key: &str, us: u64) {
    if us >= 1_000 && enabled() {
        insert(
            &mut FRESH.lock().unwrap_or_else(|e| e.into_inner()),
            key,
            us,
        );
    }
}

fn read(dir: &Path) -> Scores {
    let mut scores = Scores::new();
    let path = dir.join(FILE);
    if path
        .metadata()
        .is_ok_and(|m| m.len() <= (LIMIT * 64) as u64)
        && let Ok(text) = std::fs::read_to_string(path)
    {
        for line in text.lines() {
            if let Some((key, value)) = line.split_once(' ')
                && let Ok(us) = value.parse()
            {
                insert(&mut scores, key, us);
            }
        }
    }
    scores
}

pub(super) fn waiting() -> bool {
    enabled() && !FRESH.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

fn write(dir: &Path, scores: &Scores) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = dir.join(format!("{FILE}.{}.new", std::process::id()));
    let mut f = std::fs::File::create_new(&tmp)?;
    let result = (|| {
        for (key, value) in scores {
            writeln!(f, "{key} {value}")?;
        }
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, dir.join(FILE))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

pub(super) fn save() {
    if !waiting() {
        return;
    }
    let Some(dir) = super::blobs::dir() else {
        return;
    };
    static WRITER: Mutex<()> = Mutex::new(());
    let _guard = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = std::mem::take(&mut *FRESH.lock().unwrap_or_else(|e| e.into_inner()));
    if fresh.is_empty() {
        return;
    }
    let mut scores = read(dir);
    for (key, us) in &fresh {
        insert(&mut scores, key, *us);
    }
    if let Err(error) = write(dir, &scores) {
        let mut pending = FRESH.lock().unwrap_or_else(|e| e.into_inner());
        for (key, us) in fresh {
            insert(&mut pending, &key, us);
        }
        tracing::warn!(%error, "pipeline waits: save failed");
    }
}

fn order<T>(items: &mut [T], scores: &Scores, key: impl Fn(&T) -> Option<&str>) {
    if !scores.is_empty() {
        items.sort_by_cached_key(|p| {
            std::cmp::Reverse(
                key(p)
                    .and_then(|k| scores.get(k))
                    .copied()
                    .unwrap_or_default(),
            )
        });
    }
}

// Move previously drawn state variants of expensive pipelines just
// behind the recorded misses. Never synthesize a descriptor or add work
// to the queue. A shared pixel shader alone is too weak a predictor.
fn predict(items: &mut [super::created::Prepared], used: &std::collections::HashSet<String>, scores: &Scores) -> usize {
    let seeds: std::collections::HashSet<_> = items.iter()
        .filter(|p| p.shaders.len() >= 2 && scores.get(&p.key).is_some_and(|&us| us >= 8_000))
        .map(|p| p.shaders.clone()).collect();
    if seeds.is_empty() {
        return 0;
    }
    let mut count = 0;
    let mut next = items.iter().take_while(|p| scores.contains_key(&p.key)).count();
    for i in next..items.len() {
        if used.contains(&items[i].key) && seeds.contains(&items[i].shaders) {
            items[next..=i].rotate_right(1);
            next += 1;
            count += 1;
            if count == 32 { break; }
        }
    }
    count
}

#[test]
fn expensive_draw_predicts_only_used_matching_variants_and_preserves_wait_order() {
    let item = |key: &str, vs: &str| super::created::Prepared {
        shaders: vec![("vertex", vs.to_owned()), ("pixel", "p".to_owned())],
        graphics: None,
        key: key.to_owned(),
    };
    let mut list = [item("slow", "v"), item("other", "x"), item("unused", "v"), item("peer", "v")];
    let used = ["other".to_owned(), "peer".to_owned()].into_iter().collect();
    let mut scores = Scores::from([("slow".to_owned(), 7999)]);
    assert_eq!(predict(&mut list, &used, &scores), 0);
    scores.insert("slow".to_owned(), 8000);
    assert_eq!(predict(&mut list, &used, &scores), 1);
    assert_eq!(list.map(|p| p.key), ["slow", "peer", "other", "unused"]);
}

/// A quad variant's wait is recorded under its own key, but the catalog
/// contains the base. Match only bases that actually requested a variant.
pub(super) fn slow_quads(
    items: &[super::created::Prepared],
    variant_key: fn(&str) -> String,
) -> std::collections::HashSet<String> {
    if !enabled() || std::env::var("JAXE_PREWARM_SLOW_QUADS").as_deref() != Ok("1") {
        return Default::default();
    }
    let Some(dir) = super::blobs::dir() else { return Default::default() };
    let scores = read(dir);
    if scores.is_empty() {
        return Default::default();
    }
    let bases = super::created::quads();
    let eligible = items.iter()
        .filter(|item| item.graphics.is_some() && bases.contains(&item.key))
        .map(|item| item.key.as_str());
    select_slow_quads(eligible, variant_key, &scores)
}

fn select_slow_quads<'a>(
    bases: impl Iterator<Item = &'a str>,
    variant_key: fn(&str) -> String,
    scores: &Scores,
) -> std::collections::HashSet<String> {
    let mut ranked: Vec<_> = bases.filter_map(|base| {
        let us = *scores.get(&variant_key(base))?;
        (us >= 250_000).then_some((std::cmp::Reverse(us), base))
    }).collect();
    ranked.sort_unstable();
    ranked.into_iter().take(32).map(|(_, base)| base.to_owned()).collect()
}

#[test]
fn variant_warmup_ignores_base_waits_and_keeps_only_the_slowest_variants() {
    let mut scores = Scores::from([("base".into(), 900_000), ("qfast".into(), 249_999)]);
    let mut bases = vec!["base".to_owned(), "fast".to_owned()];
    for i in 0..33 {
        bases.push(i.to_string());
        scores.insert(format!("q{i}"), 250_000 + i);
    }
    let selected = select_slow_quads(bases.iter().map(String::as_str), |k| format!("q{k}"), &scores);
    assert_eq!(selected.len(), 32);
    assert!(selected.contains("32"));
    assert!(!selected.contains("base") && !selected.contains("fast") && !selected.contains("0"));
}

pub(super) fn prioritize(items: &mut [super::created::Prepared], used: &std::collections::HashSet<String>) {
    if enabled()
        && let Some(dir) = super::blobs::dir()
    {
        // A non-stream graphics PSO also has no graphics state here.
        // Match the same stage test as Pending::computes.
        let scores = read(dir);
        let mut matched = 0usize;
        order(items, &scores, |p| {
            (!matches!(p.shaders.as_slice(), [("compute", _)])).then_some(p.key.as_str())
        });
        for item in items.iter().take(LIMIT) {
            if !scores.contains_key(&item.key) {
                break;
            }
            matched += 1;
        }
        let predicted = if jaxe_core::config::driving().predict {
            predict(items, used, &scores)
        } else {
            0
        };
        tracing::info!(matched, predicted, "pipeline waits: listed graphics prioritized");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peaks_survive_reload_with_stable_fallback_and_bounded_history() {
        let dir = std::env::temp_dir().join(format!("jaxe-waits-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(FILE), "bad 10000\nbroken\n").unwrap();
        let mut scores = read(&dir);
        assert!(scores.is_empty());
        for i in 0..140 {
            insert(&mut scores, &format!("{i:032x}"), 1000 + i);
        }
        let key = |n: u32| format!("{n:032x}");
        insert(&mut scores, &key(15), 90_000);
        insert(&mut scores, &key(15), 1_100);
        write(&dir, &scores).unwrap();
        let saved = read(&dir);
        assert_eq!(saved.len(), LIMIT);
        let mut keys = [key(3), key(139), key(1), key(15)];
        order(&mut keys, &saved, |k| Some(k));
        assert_eq!(keys, [key(15), key(139), key(3), key(1)]);
        std::fs::remove_file(dir.join(FILE)).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
