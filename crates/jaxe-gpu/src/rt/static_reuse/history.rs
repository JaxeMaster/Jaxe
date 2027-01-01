//! A history match never grants permission to skip a build. Optional bench
//! replay uses window-local ordinals, never fingerprints or GPU addresses.
use super::{Mutex, OnceLock, Recipe, gates, pool::Positions};
use std::collections::{HashSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

const WINDOW: usize = 16_384;
#[derive(Default)]
struct History {
    inputs: HashSet<u64>,
    recipes: HashMap<u64, (usize, usize)>, // first and most recent admission
    admissions: usize,
}

static HISTORY: OnceLock<Mutex<History>> = OnceLock::new();

pub(super) fn fingerprints(recipe: &Recipe) -> (u64, u64) {
    fn fingerprint(v: &impl Hash) -> u64 {
        let mut h = DefaultHasher::new();
        v.hash(&mut h);
        h.finish()
    }
    (fingerprint(&recipe.sources), fingerprint(recipe))
}

pub(super) fn remember((inputs, recipe): (u64, u64), slab: u64, limit: usize, positions: Positions) {
    let Ok(mut h) = HISTORY.get_or_init(Default::default).try_lock() else {
        gates::note(&gates::BLAS_HISTORY_BUSY);
        return;
    };
    if h.admissions == WINDOW {
        h.inputs.clear();
        h.recipes.clear();
        h.admissions = 0;
        gates::note(&gates::BLAS_HISTORY_RESET);
    }
    h.admissions += 1;
    h.inputs.insert(inputs);
    let seq = h.admissions;
    let row = h.recipes.entry(recipe).or_insert((seq, seq));
    row.1 = seq;
    let tag = row.0;
    drop(h);
    #[cfg(feature = "bench")]
    tracing::debug!(target: "jaxe_blas_replay", seq, tag, slab, limit,
        len = positions.len, first = positions.at / super::POOL_CHUNK,
        last = (positions.at + positions.len - 1) / super::POOL_CHUNK, "admit");
    #[cfg(not(feature = "bench"))]
    let _ = (tag, slab, limit, positions);
}

fn distance(age: usize) -> &'static std::sync::atomic::AtomicU64 {
    match age {
        0..64 => &gates::BLAS_MISS_LT64,
        64..128 => &gates::BLAS_MISS_LT128,
        128..512 => &gates::BLAS_MISS_LT512,
        _ => &gates::BLAS_MISS_OLDER,
    }
}

// Multiple rows can have the same source ID. A later successful match
// takes precedence over every earlier rejection in the shortlist.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Restored,
    Held,
    Different,
    Missing,
}

fn outcome(restored: bool, matched_recipe: bool, matched_sources: bool) -> Outcome {
    if restored {
        Outcome::Restored
    } else if matched_recipe {
        Outcome::Held
    } else if matched_sources {
        Outcome::Different
    } else {
        Outcome::Missing
    }
}

pub(super) fn lookup(next: &Recipe, restored: bool, matched_recipe: bool, matched_sources: bool) {
    let result = outcome(restored, matched_recipe, matched_sources);
    match result {
        Outcome::Restored => {}
        Outcome::Held => gates::note(&gates::BLAS_HELD),
        Outcome::Different => gates::note(&gates::BLAS_DIFFERENT_RECIPE),
        Outcome::Missing => gates::note(&gates::BLAS_NOT_RETAINED),
    }
    let missing = result == Outcome::Missing;
    if !missing && !(cfg!(feature = "bench")
        && tracing::enabled!(target: "jaxe_blas_replay", tracing::Level::DEBUG))
    {
        return;
    }
    let Some(history) = HISTORY.get() else { return };
    let (inputs, recipe) = fingerprints(next);
    let Ok(h) = history.try_lock() else {
        gates::note(&gates::BLAS_HISTORY_BUSY);
        return;
    };
    let seen = h.recipes.get(&recipe).copied();
    if missing && h.inputs.contains(&inputs) {
        gates::note(&gates::BLAS_SEEN_INPUTS);
        if let Some((_, last)) = seen {
            gates::note(&gates::BLAS_SEEN_RECIPE);
            gates::note(distance(h.admissions - last));
        }
    }
    #[cfg(feature = "bench")]
    if let Some((tag, _)) = seen {
        let seq = h.admissions;
        drop(h);
        tracing::debug!(target: "jaxe_blas_replay", seq, tag, ?result, "lookup");
    }
}

#[test]
fn trace_reports_only_the_final_lookup_outcome() {
    assert_eq!(outcome(true, true, true), Outcome::Restored);
    assert_eq!(outcome(false, true, true), Outcome::Held);
    assert_eq!(outcome(false, false, true), Outcome::Different);
    assert_eq!(outcome(false, false, false), Outcome::Missing);
}

#[test]
fn age_counts_intervening_admissions_at_each_boundary() {
    for (n, expected) in [(0, &gates::BLAS_MISS_LT64), (63, &gates::BLAS_MISS_LT64),
        (64, &gates::BLAS_MISS_LT128), (127, &gates::BLAS_MISS_LT128),
        (128, &gates::BLAS_MISS_LT512), (511, &gates::BLAS_MISS_LT512),
        (512, &gates::BLAS_MISS_OLDER)] {
        assert!(std::ptr::eq(distance(n), expected));
    }
}
