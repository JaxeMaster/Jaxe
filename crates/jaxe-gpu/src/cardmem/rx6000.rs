//! RX 6000 Auto. Sample on the existing one-second maintenance sweep.
//! Distance priority inspired by vodka-rdna 44bcbcb and LarpCity #5691.
//! Only a relaxed byte load is needed in the texture band hook.
use super::Figures;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU8, Ordering::Relaxed},
};

static ENABLED: AtomicBool = AtomicBool::new(false);
static LEVEL: AtomicU8 = AtomicU8::new(0);

fn matches_card(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.split_once("RX").is_some_and(|(_, model)| {
        let digits = model
            .trim_start()
            .bytes()
            .take_while(u8::is_ascii_digit)
            .collect::<Vec<_>>();
        digits.len() == 4 && digits[0] == b'6'
    })
}

pub(crate) fn init(name: &str, amd: bool) -> bool {
    // Profile-only smoke test. Never spoof device feature queries or driver
    // workarounds. The launcher also selects the 12 GB streaming policy.
    let forced = amd && std::env::var("JAXE_TEST_RX6700XT").is_ok_and(|v| v.trim() == "1");
    if forced {
        tracing::info!(
            actual = %name.trim_end_matches(char::from(0)),
            "SMOKE ONLY: RX 6700 XT adaptive profile forced on real AMD adapter"
        );
    }
    let supported = amd && (matches_card(name) || forced);
    let enabled = supported
        && !std::env::var("JAXE_RX6000_AUTO")
            .is_ok_and(|s| s.trim() == "0" || s.trim().eq_ignore_ascii_case("off"));
    ENABLED.store(enabled, Relaxed);
    if supported {
        tracing::info!(enabled, "RX 6000 adaptive streaming and shading");
    }
    supported
}

pub(crate) fn enabled() -> bool {
    ENABLED.load(Relaxed)
}

#[derive(Default)]
struct Control {
    level: u8,
    hot: u8,
    cool: u8,
}

impl Control {
    fn sample(&mut self, f: Option<Figures>, paused: bool) {
        let Some(f) = f.filter(|f| f.budget > 0 && f.target() > 0 && !paused) else {
            self.hot = 0;
            self.cool = 0;
            return;
        };
        let target = f.target();
        // Keep nearby textures intact unless the actual budget has been exceeded.
        let limit = if f.used > f.budget {
            3
        } else if f.used > target {
            2
        } else {
            0
        };
        if self.level < limit {
            self.hot += 1;
            self.cool = 0;
            if self.hot >= 2 {
                self.hot = 0;
                self.level += 1;
            }
        } else {
            self.hot = 0;
            let spare = target.saturating_sub(f.used);
            let restore = self.level == 3 && f.used <= target
                || spare >= (f.budget / 16).clamp(128 << 20, 512 << 20);
            if self.level > 0 && restore {
                self.cool += 1;
                if self.cool >= 8 {
                    self.level -= 1;
                    self.cool = 0;
                }
            } else {
                self.cool = 0;
            }
        }
    }
}

pub(crate) fn sweep() {
    if !enabled() {
        return;
    }
    static STATE: Mutex<Control> = Mutex::new(Control {
        level: 0,
        hot: 0,
        cool: 0,
    });
    let figures = super::figures();
    let paused = crate::pager::in_stream_pause();
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.sample(figures, paused);
    let level = state.level;
    drop(state);
    if LEVEL.swap(level, Relaxed) != level {
        tracing::info!(level, ?figures, "RX 6000 texture pressure changed");
    }
}
pub(crate) fn trim_early() -> bool {
    LEVEL.load(Relaxed) > 0
}

fn drop_for(level: u8, band: u32, manual: u32) -> u32 {
    // Respect explicit lower detail without adding another penalty to it.
    let adaptive = match level {
        1 if band == 1 => 1,
        2 if band <= 2 => 1,
        3.. => 1,
        _ => 0,
    };
    manual.max(adaptive)
}

pub(super) fn drop_at(band: u32, manual: u32) -> u32 {
    drop_for(LEVEL.load(Relaxed), band, manual)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generation_is_specific() {
        for name in ["AMD Radeon RX 6700 XT", "RX 6700M", "RX6600M", "RX 6950 XT"] {
            assert!(matches_card(name));
        }
        for name in [
            "RX 660",
            "RX 7600M XT",
            "RX 9070 XT",
            "Radeon 680M",
            "RX 60000",
        ] {
            assert!(!matches_card(name));
        }
    }
    #[test]
    fn pressure_is_sustained_and_reversible() {
        let mut c = Control::default();
        let card = |used: u64| {
            Some(Figures {
                used: used << 20,
                budget: 10240 << 20,
                system: 10240 << 20,
            })
        };
        let hot = card(10100);
        c.sample(hot, false);
        c.sample(None, false);
        c.sample(hot, false);
        c.sample(hot, true);
        c.sample(
            Some(Figures {
                budget: 0,
                used: 1,
                system: 0,
            }),
            false,
        );
        assert_eq!(c.level, 0);
        for _ in 0..8 {
            c.sample(hot, false);
        }
        assert_eq!(c.level, 2);
        for _ in 0..2 {
            c.sample(card(10500), false);
        }
        assert_eq!(c.level, 3);
        for _ in 0..7 {
            c.sample(card(7000), false);
        }
        assert_eq!(c.level, 3);
        for _ in 0..17 {
            c.sample(card(7000), false);
        }
        assert_eq!(c.level, 0);
    }
    #[test]
    fn protect_near_detail_and_manual_quality() {
        assert_eq!(drop_for(1, 1, 0), 1);
        assert_eq!(drop_for(1, 2, 0), 0);
        assert_eq!(drop_for(2, 2, 0), 1);
        assert_eq!(drop_for(2, 3, 0), 0);
        assert_eq!(drop_for(3, 3, 0), 1);
        assert_eq!(drop_for(3, 2, 1), 1);
        assert_eq!(drop_for(2, 2, 2), 2);
    }
}
