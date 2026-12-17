//! One decision per maintenance sweep. Capacity selects a policy once. DXGI
//! reports the changing process budget independently of that selection.
//! Distance priority follows vodka-rdna 44bcbcb and LarpCity #5691.
//! Only the published byte is read in the texture band hook.
use std::sync::{
    Mutex,
    atomic::{AtomicU8, AtomicU64, Ordering::Relaxed},
};

static SIZE: AtomicU8 = AtomicU8::new(0);
static LEVEL: AtomicU8 = AtomicU8::new(0);
static STALLS: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);
const MIB: u64 = 1 << 20;

fn profile(bytes: u64, discrete: bool) -> u8 {
    if !discrete {
        return 0;
    }
    [8u8, 10, 12]
        .into_iter()
        .find(|&gb| bytes.abs_diff(u64::from(gb) << 30) <= 256 * MIB)
        .unwrap_or(0)
}

pub(crate) fn init(bytes: u64, discrete: bool) {
    // Explicit smoke tests change only the policy, never hardware features.
    let policy_bytes = std::env::var("JAXE_TEST_VRAM_GB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| matches!(n, 8 | 10 | 12))
        .map_or(bytes, |n| n << 30);
    let size = if std::env::var("JAXE_MEMORY_AUTO").is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false"
        )
    }) {
        0
    } else {
        profile(policy_bytes, discrete)
    };
    SIZE.store(size, Relaxed);
    tracing::info!(
        size, bytes, policy_bytes, discrete, target = ?super::target_pct().or_else(percent),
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
pub(crate) fn percent() -> Option<u64> {
    target_for(SIZE.load(Relaxed))
}
fn target_for(size: u8) -> Option<u64> {
    match size {
        8 => Some(88),
        10 => Some(90),
        12 => Some(92),
        _ => None,
    }
}
pub(crate) fn level() -> u8 {
    LEVEL.load(Relaxed)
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
        (1.., 8) => 3000,
        (1.., 12) => 8000,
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
    fn host_hot(self) -> bool {
        self.shared
            .is_some_and(|(used, budget)| budget > 0 && used >= budget - budget / 10)
            || self
                .free
                .is_some_and(|(ram, commit)| ram < 2048 * MIB || commit < 2048 * MIB)
    }
}

#[derive(Default)]
struct Control {
    level: u8,
    hot: u8,
    cool: u8,
    starved: u8,
    stalled: u8,
    backoff: u8,
    since_restore: Option<u8>,
}
impl Control {
    fn sample(&mut self, size: u8, signal: Option<Signals>) {
        let Some(s) = signal.filter(|s| s.budget > 0 && s.target > 0) else {
            self.hot = 0;
            self.cool = 0;
            self.starved = 0;
            self.stalled = 0;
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
        self.stalled = if s.stalls > 0 {
            self.stalled.saturating_add(1)
        } else {
            0
        };
        // Give the managed pool its five two-second growth ticks first.
        let hungry = self.starved >= if tight || host || size == 8 { 2 } else { 12 };
        let emergency = over || (self.stalled >= 2 && (tight || host));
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
        if self.level < limit {
            self.cool = 0;
            self.hot = self.hot.saturating_add(1);
            if self.level == 0 || emergency || critical || self.hot >= if size == 8 { 1 } else { 2 }
            {
                if self.since_restore.take().is_some_and(|age| age <= 12) {
                    self.backoff = (self.backoff + 1).min(2);
                }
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
                && s.stalls == 0
                && spare >= (s.budget / 16).clamp(128 * MIB, 512 * MIB);
            if self.level > 0 && (calm || (self.level == 4 && !emergency)) {
                self.cool += 1;
                if self.cool >= 8 << self.backoff {
                    self.level -= 1;
                    self.cool = 0;
                    self.since_restore = Some(0);
                }
            } else {
                self.cool = 0;
            }
            if self.level == 0 && calm && self.since_restore.is_some_and(|age| age > 32) {
                self.backoff = 0;
            }
        }
    }
}

pub(crate) fn sweep() {
    let size = SIZE.load(Relaxed);
    if size == 0 {
        return;
    }
    static STATE: std::sync::LazyLock<Mutex<Control>> = std::sync::LazyLock::new(Default::default);
    let refused = crate::pager::take_refusals();
    let stalls = STALLS.swap(0, Relaxed);
    let (figures, _, shared) = super::look();
    let signal = figures
        .filter(|_| !crate::pager::in_stream_pause())
        .map(|f| Signals {
            budget: f.budget,
            used: f.used,
            target: f.target(),
            refused,
            stalls,
            free: crate::host::memory_headroom(),
            shared,
        });
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.sample(size, signal);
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
    let size = SIZE.load(Relaxed);
    let level = level();
    let name = ["Normal", "Elevated", "High", "Critical", "Emergency"][level as usize];
    enabled().then(|| {
        format!(
            "{size} GB {name} / {} MiB freed",
            RELEASED.load(Relaxed) >> 20
        )
    })
}
pub(super) fn drop_at(band: u32, manual: u32) -> u32 {
    drop_for(level(), band, manual)
}
fn drop_for(level: u8, band: u32, manual: u32) -> u32 {
    manual.max(u32::from(match level {
        2 => band == 1,
        3 => band <= 2,
        4 => true,
        _ => false,
    }))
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
    fn discrete_only() {
        assert_eq!(
            [8, 10, 12, 16].map(target_for),
            [Some(88), Some(90), Some(92), None]
        );
        for n in [8, 10, 12] {
            assert_eq!(profile((n << 30) - MIB, true), n as u8);
            assert_eq!(profile(n << 30, false), 0);
        }
        for n in [0, 6, 9, 11, 14, 16] {
            assert_eq!(profile(n << 30, true), 0);
        }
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
        c.sample(8, None);
        let s = Signals {
            stalls: 1,
            shared: Some((91, 100)),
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
    fn profile_ramp_and_recovery() {
        for size in [8, 10, 12] {
            let mut c = Control::default();
            let hot = Signals {
                used: 9100 * MIB,
                ..healthy()
            };
            c.sample(size, Some(hot));
            assert_eq!(c.level, 1);
            c.sample(size, Some(hot));
            assert_eq!(c.level, if size == 8 { 2 } else { 1 });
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
        assert_eq!(drop_for(2, 1, 0), 1);
        assert_eq!(drop_for(2, 2, 0), 0);
        assert_eq!(drop_for(3, 2, 0), 1);
        assert_eq!(drop_for(3, 3, 0), 0);
        assert_eq!(drop_for(4, 3, 0), 1);
        assert_eq!(drop_for(4, 3, 2), 2);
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
