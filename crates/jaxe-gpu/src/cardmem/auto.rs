//! Sample once per second during submission. Capacity selects a policy once. DXGI
//! reports the changing process budget independently of that selection.
//! Distance priority follows vodka-rdna 44bcbcb and LarpCity #5691.
//! The texture band hook only reads published atomics.
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed},
};

static SIZE: AtomicU8 = AtomicU8::new(0);
static LEVEL: AtomicU8 = AtomicU8::new(0);
static PAGING_PENDING: AtomicBool = AtomicBool::new(false);
static URGENT_TRIM: AtomicBool = AtomicBool::new(false);
// Only memory pressure should prevent a full pool from growing. In particular,
// a stream refusal can be a symptom of an excessively small pool.
static BLOCK_POOL_GROWTH: AtomicBool = AtomicBool::new(false);
static STALLS: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);
const MIB: u64 = 1 << 20;

pub(super) fn profile(bytes: u64, discrete: bool) -> u8 {
    if !discrete || bytes == 0 {
        return 0;
    }
    // Some adapters report slightly less than the nominal capacity. For
    // fractional sizes outside that tolerance, use the lower whole GiB tier.
    (bytes.saturating_add(256 * MIB) >> 30).clamp(1, u64::from(u8::MAX)) as u8
}

pub(crate) fn requested() -> bool {
    !std::env::var("JAXE_MEMORY_AUTO").is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false"
        )
    })
}

pub(crate) fn init(bytes: u64, discrete: bool) {
    // Explicit smoke tests change only the policy, never hardware features.
    let policy_bytes = std::env::var("JAXE_TEST_VRAM_GB")
        .ok()
        .and_then(|v| v.trim().parse::<u8>().ok())
        .filter(|&n| n != 0)
        .map_or(bytes, |n| u64::from(n) << 30);
    let size = if requested() { profile(policy_bytes, discrete) } else { 0 };
    SIZE.store(size, Relaxed);
    tracing::info!(
        size, bytes, policy_bytes, discrete, adaptive = enabled(),
        target = ?super::target_pct().or_else(percent),
        "automatic memory profile (0 inactive)"
    );
}
pub(crate) fn pool_capacity(physical: u64) -> u64 {
    match SIZE.load(Relaxed) {
        0 => physical,
        size => u64::from(size) << 30,
    }
}
pub(crate) fn enabled() -> bool {
    SIZE.load(Relaxed) != 0
}

/// Extra room for transient FG allocations, in addition to what DXGI already counts.
pub(crate) fn fg_reserve() -> u64 {
    if crate::dlssfg::generated_each() != 0 || crate::xefg::active() {
        256 * MIB
    } else {
        0
    }
}

/// A descriptor writer may hold locks needed by the allocator. Only signal here.
pub(crate) fn paging_stall() {
    PAGING_PENDING.store(true, Relaxed);
}

pub(crate) fn take_urgent_trim() -> bool {
    URGENT_TRIM.swap(false, Relaxed)
}

pub(crate) fn percent() -> Option<u64> {
    target_for(SIZE.load(Relaxed))
}
fn target_for(size: u8) -> Option<u64> {
    match size {
        0 => None,
        1..=9 => Some(88),
        10..=11 => Some(90),
        12.. => Some(92),
    }
}
pub(crate) fn level() -> u8 {
    LEVEL.load(Relaxed)
}
pub(crate) fn block_pool_growth() -> bool {
    BLOCK_POOL_GROWTH.load(Relaxed)
}
pub(crate) fn stall() {
    STALLS.fetch_add(1, Relaxed);
}
pub(crate) fn released(bytes: u64) {
    if enabled() {
        RELEASED.fetch_add(bytes, Relaxed);
    }
}
pub(crate) fn trim_ms() -> u64 {
    match (level(), SIZE.load(Relaxed)) {
        (4, _) => 1000,
        (3, _) => 2000,
        (1.., 1..=6) => 2000,
        (1.., 7..=9) => 3000,
        (1.., 12..) => 8000,
        _ => 5000,
    }
}

#[derive(Default, Debug, Clone, Copy)]
struct Signals {
    used: u64,
    target: u64,
    budget: u64,
    shared: Option<(u64, u64)>,
    free: Option<(u64, u64)>,
    refused: u64,
    stalls: u64,
}
impl Signals {
    fn with_refusals(mut self, room: u64, budget: u64, growing: bool) -> Self {
        // A pool-limit miss during the growth window is not a shortage
        // of card memory. Never hide a room miss or current host pressure.
        self.refused = if growing && !self.block_growth() {
            room
        } else {
            room.saturating_add(budget)
        };
        self
    }

    fn block_growth(self) -> bool {
        self.target == 0 || self.used >= self.target || self.host_hot()
    }
    fn host_hot(self) -> bool {
        // A tight non-local segment alone need not mean spill. As in LarpCity,
        // require substantial local use as well. Physical and commit pressure
        // remain independently actionable.
        (self.used >= self.budget - self.budget / 4
            && self
                .shared
                .is_some_and(|(used, budget)| budget > 0 && used >= budget - budget / 20))
            || self
                .free
                .is_some_and(|(ram, commit)| ram < 2048 * MIB || commit < 2048 * MIB)
    }
}

#[derive(Default)]
struct Control {
    budget_latched: bool,
    level: u8,
    hot: u8,
    cool: u8,
    starved: u8,
    stalled: u8,
    backoff: u8,
    since_restore: Option<u8>,
    recover_middle: bool,
    steady: u8,
}
impl Control {
    // A real paging wait with little room starts reclamation immediately.
    // Repeated reports between samples must not skip straight to near textures.
    fn paging_wait(&mut self, used: u64, target: u64) -> bool {
        if target == 0 || used < target {
            return false;
        }
        if self.level == 0 {
            self.note_pressure();
            self.level = 1;
        }
        self.cool = 0;
        self.steady = 0;
        true
    }

    fn note_pressure(&mut self) {
        if self.since_restore.take().is_some_and(|age| age <= 12) {
            self.backoff = (self.backoff + 1).min(2);
        }
    }

    fn sample(&mut self, size: u8, signal: Option<Signals>) {
        let Some(s) = signal.filter(|s| s.budget > 0 && s.target > 0) else {
            self.hot = 0;
            self.cool = 0;
            self.starved = 0;
            self.stalled = 0;
            self.steady = 0;
            return;
        };
        let over = s.used > s.budget;
        let tight = s.used >= s.target;
        let host = s.host_hot();
        self.starved = if s.refused > 0 {
            self.starved.saturating_add(1)
        } else {
            0
        };
        self.stalled = if s.stalls > 0 && (tight || host) {
            self.stalled.saturating_add(1)
        } else {
            0
        };
        // Give the managed pool its five two-second growth ticks first.
        let hungry = self.starved >= if tight || host || size < 10 { 2 } else { 12 };
        let emergency = over || self.stalled >= 2;
        let critical = s.free.is_some_and(|(_, commit)| commit < 512 * MIB);
        let limit = if emergency {
            4
        } else if critical || tight || hungry {
            3
        } else if host {
            2
        } else {
            0
        };
        if let Some(age) = self.since_restore.as_mut() {
            *age = age.saturating_add(1);
        }
        // At level 3 a little host pressure permits easing to level 2,
        // but once it clears the full recovery margin can block that same
        // step indefinitely. Allow just this step after a longer quiet spell.
        let middle = self.recover_middle
            && (7..=9).contains(&size)
            && self.level == 3
            && self.backoff < 2
            && limit == 0
            && s.refused == 0
            && s.stalls == 0
            && s.target.saturating_sub(s.used) >= 256 * MIB;
        self.steady = if middle { self.steady + 1 } else { 0 };
        if self.level < limit {
            self.cool = 0;
            self.hot = self.hot.saturating_add(1);
            if self.level == 0 || emergency || critical || self.hot >= if size < 10 { 1 } else { 2 }
            {
                self.note_pressure();
                self.level = if emergency && (self.stalled >= 2 || critical) {
                    4
                } else if critical {
                    3
                } else {
                    self.level + 1
                };
                self.hot = 0;
            }
        } else {
            self.hot = 0;
            let spare = s.target.saturating_sub(s.used);
            let calm = limit == 0
                && s.refused == 0
                && spare >= (s.budget / 16).clamp(128 * MIB, 512 * MIB);
            // Drop back to the remaining pressure floor, even if some host
            // pressure persists. Unrelated slow GPU waits cannot pin quality.
            let ease = self.level > limit && (self.level == 4 || (limit != 0 && s.refused == 0));
            if self.level > 0 && (calm || ease) {
                self.cool += 1;
            } else {
                self.cool = 0;
            }
            if self.cool >= 8 << self.backoff || self.steady >= 16 << self.backoff {
                self.level -= 1;
                self.cool = 0;
                self.steady = 0;
                self.since_restore = Some(0);
            }
            if self.level == 0 && calm && self.since_restore.is_some_and(|age| age > 32) {
                self.backoff = 0;
            }
        }
    }
}

fn due(last: &AtomicU64, now: u64) -> bool {
    let previous = last.load(Relaxed);
    now.saturating_sub(previous) >= 1000
        && last
            .compare_exchange(previous, now, Relaxed, Relaxed)
            .is_ok()
}

/// Request one early sweep per excursion. Rearm only after at least
/// 2% headroom so a noisy budget cannot trigger a sweep every sample.
fn budget_crossing(latched: &mut bool, sample: Option<Signals>) -> bool {
    let Some(s) = sample.filter(|s| s.budget > 0 && s.target > 0) else {
        return false;
    };
    if s.used <= s.budget - s.budget / 50 {
        *latched = false;
    }
    if !*latched && s.used > s.budget && s.used >= s.target {
        *latched = true;
        return true;
    }
    false
}

#[test]
fn budget_crossing_sweeps_once_and_requires_headroom_to_rearm() {
    let mut latched = false;
    let sample = |used| Some(Signals { used, budget: 1000, target: 920, ..Default::default() });
    assert!(!budget_crossing(&mut latched, sample(1000)));
    assert!(budget_crossing(&mut latched, sample(1010)));
    assert!(!budget_crossing(&mut latched, None));
    assert!(!budget_crossing(&mut latched, sample(990)));
    assert!(!budget_crossing(&mut latched, sample(1020)));
    assert!(!budget_crossing(&mut latched, sample(980)));
    assert!(budget_crossing(&mut latched, sample(1001)));
}

/// No GPU objects are touched here. In-flight submissions can defer the
/// separate resource sweep for many seconds.
pub(crate) fn tick(now: u64) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let size = SIZE.load(Relaxed);
    if size == 0 {
        return;
    }
    static STATE: std::sync::LazyLock<Mutex<Control>> = std::sync::LazyLock::new(|| {
        Mutex::new(Control {
            recover_middle: std::env::var("JAXE_MEMORY_MIDDLE_RECOVERY").as_deref() == Ok("1"),
            ..Default::default()
        })
    });
    let regular = due(&LAST, now);
    // VODKA-RDNA v1.4.2 (cardmem + residency) inspired the separate paging
    // signal. Never consume a second's counters or advance recovery on a fast tick.
    if PAGING_PENDING.load(Relaxed) && PAGING_PENDING.swap(false, Relaxed)
        && !crate::pager::in_stream_pause()
        && let Some(f) = super::figures()
    {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.paging_wait(f.used, f.target()) {
            STALLS.fetch_add(1, Relaxed);
            LEVEL.store(state.level, Relaxed);
            if !URGENT_TRIM.swap(true, Relaxed) {
                tracing::info!(used_mb = f.used >> 20, target_mb = f.target() >> 20,
                    "adaptive VRAM: paging wait, requesting empty card heaps");
            }
        }
    }
    if !regular {
        return;
    }
    let (room, budget, growing) = crate::pager::take_refusals();
    let stalls = STALLS.swap(0, Relaxed);
    let sample = super::look();
    let signal = sample
        .figures
        .filter(|_| !crate::pager::in_stream_pause())
        .map(|f| Signals {
            budget: f.budget,
            used: f.used,
            target: f.target(),
            refused: 0,
            stalls,
            free: crate::host::memory_headroom(),
            shared: sample.shared,
        });
    // Larger cards publish the worker's growth decision via take_refusals.
    let growing = if size < 10 {
        crate::pager::adjust_small_pool(
            signal.filter(|s| s.target > 0).map(|s| {
                if s.host_hot() { 0 } else { s.target.saturating_sub(s.used) }
            }),
            room,
            budget,
        )
    } else {
        growing
    };
    let signal = signal.map(|s| s.with_refusals(room, budget, growing));
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    static EARLY_TRIM: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("JAXE_BUDGET_CROSSING_TRIM").as_deref() == Ok("1")
    });
    if *EARLY_TRIM && budget_crossing(&mut state.budget_latched, signal) {
        // The normal trim site rechecks current pressure and releases only
        // empty card heaps. Do not advance texture loss or reset its timer.
        URGENT_TRIM.store(true, Relaxed);
    }
    state.sample(size, signal);
    BLOCK_POOL_GROWTH.store(signal.is_none_or(Signals::block_growth), Relaxed);
    let level = state.level;
    if LEVEL.swap(level, Relaxed) != level {
        tracing::info!(
            size,
            level,
            ?signal,
            released_mb = RELEASED.load(Relaxed) >> 20,
            "automatic memory pressure changed"
        );
    }
}
pub(crate) fn status() -> Option<String> {
    enabled().then(|| status_text(level(), RELEASED.load(Relaxed)))
}

/// The pressure level and the memory freed so far, short enough to share a
/// panel row with its label. The VRAM row above already gives the card's size.
pub(crate) fn status_text(level: u8, released: u64) -> String {
    let name = ["Normal", "Elevated", "High", "Critical", "Emergency"][level as usize];
    let mib = released >> 20;
    let freed = match mib {
        0..1024 => format!("{mib} MiB"),
        1024..10_240 => format!("{:.1} GiB", mib as f64 / 1024.0),
        _ => format!("{} GiB", mib >> 10),
    };
    format!("{name}, {freed} freed")
}
pub(super) fn drop_at(band: u32, manual: u32) -> u32 {
    drop_for(SIZE.load(Relaxed), level(), band, manual)
}

fn drop_for(size: u8, level: u8, band: u32, manual: u32) -> u32 {
    // On cards up to 6 GiB allow a second step at mid-distance
    // under Critical pressure and nearby only under Emergency pressure.
    let max_drop = if (1..=6).contains(&size) { 2 } else { 1 };
    let adaptive = match level {
        2 if band == 1 => 1,
        3 if band <= 2 => max_drop,
        4 => max_drop,
        _ => 0,
    };
    manual.max(adaptive)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn healthy() -> Signals {
        Signals {
            budget: 10000 * MIB,
            target: 9000 * MIB,
            used: 6000 * MIB,
            ..Default::default()
        }
    }
    #[test]
    fn all_reported_discrete_capacities_select_a_budget_tier() {
        assert_eq!(profile(0, true), 0);
        assert_eq!(target_for(0), None);
        for n in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 16, 20, 24, 32, 48, 96] {
            assert_eq!(profile((n << 30) - MIB, true), n as u8);
            assert_eq!(profile(n << 30, false), 0);
            let pct = if n < 10 { 88 } else if n < 12 { 90 } else { 92 };
            assert_eq!(target_for(n as u8), Some(pct));
        }
        assert_eq!(profile(16191 * MIB, true), 16);
    }
    #[test]
    fn six_gib_keeps_near_detail_until_emergency() {
        let bytes = 6_u64 << 30;
        assert_eq!(profile(bytes - 256 * MIB, true), 6);
        assert_eq!(profile(bytes + 256 * MIB, true), 6);
        assert_eq!(profile(bytes - 257 * MIB, true), 5);
        assert_eq!(profile(bytes + 257 * MIB, true), 6);
        let mut c = Control::default();
        let safe = Signals {
            budget: 5226 * MIB,
            target: 5226 * MIB / 100 * target_for(6).unwrap(),
            used: 4000 * MIB,
            ..Default::default()
        };
        let refused = Signals { refused: 1, ..safe };
        for _ in 0..4 {
            c.sample(6, Some(refused));
        }
        assert_eq!(c.level, 3);
        assert_eq!(drop_for(6, c.level, 2, 1), 2);
        assert_eq!(drop_for(6, c.level, 3, 0), 0);
        assert_eq!(drop_for(6, c.level, 3, 1), 1);
        c.sample(
            6,
            Some(Signals {
                used: safe.budget + MIB,
                ..safe
            }),
        );
        assert_eq!(drop_for(6, c.level, 3, 1), 2);
        for _ in 0..32 {
            c.sample(6, Some(safe));
        }
        assert_eq!(c.level, 0);
        assert_eq!(drop_for(6, c.level, 2, 1), 1);
        assert_eq!(drop_for(6, c.level, 3, 0), 0);
    }
    #[test]
    fn budget_misses_can_wait_for_growth_but_room_misses_cannot() {
        let mut c = Control::default();
        for second in 1..=20 {
            c.sample(12, Some(healthy().with_refusals(0, 1, second >= 2)));
        }
        assert_eq!(c.level, 0);
        for (size, room, growing) in [(12, 1, true), (12, 0, false), (8, 0, false), (6, 0, false)] {
            let mut c = Control::default();
            for _ in 0..14 {
                c.sample(size, Some(healthy().with_refusals(room, 1, growing)));
            }
            assert!(c.level >= 2);
        }
        let tight = Signals { used: 9000 * MIB, ..healthy() };
        assert_eq!(tight.with_refusals(1, 2, true).refused, 3);
    }

    #[test]
    fn starvation_then_recovery() {
        let mut c = Control::default();
        for _ in 0..11 {
            c.sample(
                10,
                Some(Signals {
                    refused: 1,
                    ..healthy()
                }),
            );
        }
        assert_eq!(c.level, 0);
        for _ in 0..6 {
            c.sample(
                10,
                Some(Signals {
                    refused: 1,
                    ..healthy()
                }),
            );
        }
        assert_eq!(c.level, 3);
        for _ in 0..8 {
            c.sample(10, Some(healthy()));
        }
        assert_eq!(c.level, 2);
        for _ in 0..2 {
            c.sample(
                10,
                Some(Signals {
                    used: 9100 * MIB,
                    ..healthy()
                }),
            );
        }
        assert_eq!((c.level, c.backoff), (3, 1));
        for _ in 0..48 {
            c.sample(10, Some(healthy()));
        }
        assert_eq!(c.level, 0);
    }
    #[test]
    fn paging_wait_prompts_cleanup_once_without_advancing_texture_loss() {
        let mut c = Control::default();
        assert!(!c.paging_wait(1, 0));
        assert!(!c.paging_wait(8999, 9000));
        assert_eq!(c.level, 0);
        for size in [6, 8] {
            for _ in 0..10 {
                assert!(c.paging_wait(9000, 9000));
                assert_eq!(c.level, 1);
                assert_eq!(drop_for(size, c.level, 3, 0), 0);
            }
            let hot = Signals { used: 9100 * MIB, stalls: 1, ..healthy() };
            c.sample(size, Some(hot));
            assert_eq!(c.level, 2);
            assert_eq!(drop_for(size, c.level, 1, 0), 1);
            assert_eq!(drop_for(size, c.level, 3, 0), 0);
            c.sample(size, Some(hot));
            assert_eq!(c.level, 4);
            assert!(drop_for(size, c.level, 3, 0) > 0);
            for _ in 0..32 {
                c.sample(size, Some(healthy()));
            }
            assert_eq!(c.level, 0);
            assert_eq!(drop_for(size, c.level, 3, 0), 0);
            assert_eq!(drop_for(size, c.level, 3, 1), 1);
            assert!(c.paging_wait(9000, 9000));
            assert_eq!(c.backoff, 1);
            c = Control::default();
        }
    }

    #[test]
    fn stalls_need_corroboration() {
        let mut c = Control::default();
        for _ in 0..3 {
            c.sample(
                8,
                Some(Signals {
                    stalls: 2,
                    ..healthy()
                }),
            );
        }
        assert_eq!(c.level, 0);
        let s = Signals {
            used: 8000 * MIB,
            stalls: 1,
            shared: Some((96, 100)),
            ..healthy()
        };
        c.sample(8, Some(s));
        assert_eq!(c.level, 1);
        c.sample(8, Some(s));
        assert_eq!(c.level, 4);
        c.sample(8, None);
        assert_eq!(c.level, 4);
    }
    #[test]
    fn sample_cadence_is_independent_of_resource_sweeps() {
        let last = AtomicU64::new(0);
        assert!(!due(&last, 999));
        assert!(due(&last, 1000));
        assert!(!due(&last, 1000));
        assert!(!due(&last, 999));
        assert!(due(&last, 2000));
    }
    #[test]
    fn local_headroom_can_resolve_starvation() {
        assert!(
            !Signals {
                refused: 17,
                ..healthy()
            }
            .block_growth()
        );
        assert!(
            !Signals {
                shared: Some((99, 100)),
                ..healthy()
            }
            .block_growth()
        );
        assert!(
            Signals {
                used: 8000 * MIB,
                shared: Some((95, 100)),
                ..healthy()
            }
            .block_growth()
        );
        assert!(
            Signals {
                free: Some((1024 * MIB, 4096 * MIB)),
                ..healthy()
            }
            .block_growth()
        );
        assert!(
            Signals {
                free: Some((4096 * MIB, 1024 * MIB)),
                ..healthy()
            }
            .block_growth()
        );
        assert!(
            Signals {
                used: 9000 * MIB,
                ..healthy()
            }
            .block_growth()
        );
    }
    #[test]
    fn middle_detail_recovers_only_after_sustained_room_without_new_pressure() {
        let steady = Signals {
            budget: 7200 * MIB,
            target: 6336 * MIB,
            used: 6080 * MIB,
            ..Default::default()
        };
        let start = || Control { level: 3, recover_middle: true, ..Default::default() };
        for interruption in [
            None,
            Some(Signals { refused: 1, ..steady }),
            Some(Signals { stalls: 1, ..steady }),
            Some(Signals { used: steady.used + 1, ..steady }),
        ] {
            let mut c = start();
            for _ in 0..15 {
                c.sample(8, Some(steady));
            }
            c.sample(8, interruption);
            for _ in 0..15 {
                c.sample(8, Some(steady));
            }
            assert_eq!(drop_for(8, c.level, 2, 0), 1);
            c.sample(8, Some(steady));
            assert_eq!(drop_for(8, c.level, 2, 0), 0);
            assert_eq!(drop_for(8, c.level, 2, 1), 1);
            for _ in 0..64 {
                c.sample(8, Some(steady));
            }
            assert_eq!(c.level, 2);
        }
        for (size, enabled, backoff) in [(6, true, 0), (10, true, 0), (8, false, 0), (8, true, 2)] {
            let mut c = Control { recover_middle: enabled, backoff, ..start() };
            for _ in 0..64 {
                c.sample(size, Some(steady));
            }
            assert_eq!(c.level, 3);
        }
    }

    #[test]
    fn partial_recovery_and_unrelated_waits() {
        let mut c = Control {
            level: 3,
            ..Default::default()
        };
        for _ in 0..8 {
            c.sample(
                10,
                Some(Signals {
                    free: Some((1536 * MIB, 4096 * MIB)),
                    ..healthy()
                }),
            );
        }
        assert_eq!(c.level, 2);
        for _ in 0..16 {
            c.sample(
                10,
                Some(Signals {
                    stalls: 1,
                    ..healthy()
                }),
            );
        }
        assert_eq!(c.level, 0);
    }
    #[test]
    fn profile_ramp_and_recovery() {
        for size in [4, 6, 8, 9, 10, 12, 16, 24] {
            let mut c = Control::default();
            let hot = Signals {
                used: 9100 * MIB,
                ..healthy()
            };
            c.sample(size, Some(hot));
            assert_eq!(c.level, 1);
            c.sample(size, Some(hot));
            assert_eq!(c.level, if size < 10 { 2 } else { 1 });
            for _ in 0..5 {
                c.sample(size, Some(hot));
            }
            assert_eq!(c.level, 3);
            c.sample(
                size,
                Some(Signals {
                    used: 10100 * MIB,
                    ..healthy()
                }),
            );
            assert_eq!(c.level, 4);
            for _ in 0..8 {
                c.sample(size, Some(hot));
            }
            assert_eq!(c.level, 3);
            for _ in 0..24 {
                c.sample(size, Some(healthy()));
            }
            assert_eq!(c.level, 0);
        }
    }
    #[test]
    fn invalid_or_paused_samples_break_streaks() {
        let mut c = Control::default();
        let hot = Signals {
            used: 9100 * MIB,
            ..healthy()
        };
        c.sample(12, Some(hot));
        c.sample(12, Some(hot));
        c.sample(12, Some(Signals { budget: 0, ..hot }));
        c.sample(12, Some(hot));
        assert_eq!(c.level, 1);
        for _ in 0..7 {
            c.sample(12, Some(healthy()));
        }
        c.sample(12, None);
        c.sample(12, Some(healthy()));
        assert_eq!(c.level, 1);
    }
    #[test]
    fn protect_near_and_manual() {
        assert_eq!(drop_for(8, 2, 1, 0), 1);
        assert_eq!(drop_for(8, 2, 2, 0), 0);
        assert_eq!(drop_for(8, 3, 2, 0), 1);
        assert_eq!(drop_for(8, 3, 3, 0), 0);
        assert_eq!(drop_for(8, 4, 3, 0), 1);
        assert_eq!(drop_for(8, 4, 3, 2), 2);
        let mut c = Control::default();
        c.sample(
            12,
            Some(Signals {
                free: Some((4096 * MIB, 256 * MIB)),
                ..healthy()
            }),
        );
        assert_eq!(c.level, 3);
    }
}
