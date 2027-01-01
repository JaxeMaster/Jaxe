//! Decide once per scheduler, before spawning any reader. The launcher
//! can choose a numeric pool size automatically, including on hybrid CPUs.
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub(super) struct Policy {
    pub(super) fifo: bool,
    pub(super) leaders: usize,
    guard: bool,
    cooperate: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Decision {
    pub(super) boost: bool,
    pub(super) cooperate: bool,
}

/// Only the launcher marks its own numeric choice. If the process has a
/// smaller budget than the detected host, use the normal small-pool rule.
pub(super) fn worker_override<'a>(
    threads: usize,
    asked: Option<&'a str>,
    launcher: Option<&str>,
) -> Option<&'a str> {
    if threads <= 16 && asked == launcher {
        None
    } else {
        asked
    }
}

impl Policy {
    pub(super) fn detect() -> Self {
        let threads = jaxe_gpu::work::visible_processors().unwrap_or(0);
        let fast_cores = crate::modules::placement::fast_core_count();
        let policy = Self::choose(threads, fast_cores, super::priority().1, |key| {
            std::env::var(key).ok()
        });
        tracing::info!(
            threads,
            ?fast_cores,
            fifo = policy.fifo,
            guard = policy.guard,
            cooperate = policy.cooperate,
            "stream scheduling"
        );
        policy
    }

    fn choose(
        threads: usize,
        fast_cores: Option<usize>,
        adaptive: bool,
        get: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let enabled = |name, auto| match get(name).as_deref().map(str::trim) {
            None | Some("") => auto,
            Some(s) if s.eq_ignore_ascii_case("auto") => auto,
            Some(s) => s == "1" || s.eq_ignore_ascii_case("on") || s.eq_ignore_ascii_case("true"),
        };
        let pool = get("JAXE_DSTORAGE_WORKERS");
        let automatic = match pool.as_deref().map(str::trim) {
            None | Some("" | "auto") => true,
            Some(count) => get("JAXE_DSTORAGE_AUTO_WORKERS").as_deref() == Some(count),
        };
        // Count visible physical cores in the fastest class so extra efficiency
        // cores don't hide a small performance pool. A restricted process or a
        // host without topology can still qualify by logical processor count.
        let small = matches!(fast_cores, Some(1..=6)) || (1..=12).contains(&threads);
        // A pinned count normally opts out. Only an explicit storage trial
        // with exactly the small automatic count can re-enable cooperation.
        // Leave the count, priority override, FIFO and existing opt-outs alone.
        let matching_trial = !automatic
            && matches!(fast_cores, Some(2..=6))
            && (2..=12).contains(&threads)
            && pool.as_deref().and_then(|v| v.trim().parse::<usize>().ok())
                == Some(super::shared_workers(threads))
            && jaxe_core::support::selected(get("JAXE_SUPPORT_PACK").as_deref(), "storage");
        let eligible = adaptive && (automatic || matching_trial);
        Self {
            fifo: enabled("JAXE_STREAM_FIFO", true),
            leaders: if threads > 12 { 2 } else { 1 },
            guard: eligible && enabled("JAXE_STREAM_GUARD", small),
            cooperate: eligible && enabled("JAXE_STREAM_COOPERATE", small),
        }
    }

    pub(super) fn read(self, reader: usize, class: usize, age: Duration) -> Decision {
        let urgent = class == 2;
        let late = age >= Duration::from_millis(if urgent { 8 } else { 25 });
        Decision {
            boost: self.guard && reader == 0 && late,
            cooperate: self.cooperate && urgent && late,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(values: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        |key| {
            values
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn auto_covers_smt_off_hybrids_and_restricted_processes() {
        for (threads, fast, expected) in [
            (4, Some(4), true),
            (6, Some(6), true),
            (8, Some(4), true),
            (12, Some(6), true),
            (16, Some(6), true),
            (20, Some(6), true),
            (12, Some(8), true),
            (16, Some(8), false),
            (24, Some(12), false),
            (6, None, true),
            (12, None, true),
            (16, None, false),
            (0, None, false),
        ] {
            let p = Policy::choose(threads, fast, true, settings(&[]));
            assert!(p.fifo);
            assert_eq!(
                (p.guard, p.cooperate),
                (expected, expected),
                "{threads} {fast:?}"
            );
        }
    }

    #[test]
    fn manual_pool_or_priority_keeps_control_even_when_switches_are_forced() {
        let values = [
            ("JAXE_DSTORAGE_WORKERS", "4"),
            ("JAXE_STREAM_GUARD", "1"),
            ("JAXE_STREAM_COOPERATE", "1"),
        ];
        for p in [
            Policy::choose(6, Some(6), true, settings(&values)),
            Policy::choose(12, Some(6), false, settings(&values[1..])),
            Policy::choose(
                20,
                Some(6),
                true,
                settings(&[
                    ("JAXE_DSTORAGE_WORKERS", "4"),
                    ("JAXE_DSTORAGE_AUTO_WORKERS", "5"),
                ]),
            ),
        ] {
            assert!(p.fifo && !p.guard && !p.cooperate);
        }
    }

    #[test]
    fn support_storage_only_opts_a_matching_manual_count_into_late_reads() {
        let decide = |threads, cores, count, adaptive, guard, cooperate| {
            let p = Policy::choose(threads, cores, adaptive, settings(&[
                ("JAXE_DSTORAGE_WORKERS", count),
                ("JAXE_SUPPORT_PACK", "storage"),
                ("JAXE_STREAM_GUARD", guard),
                ("JAXE_STREAM_COOPERATE", cooperate),
            ]));
            assert!(p.fifo);
            let d = p.read(0, 2, Duration::from_millis(8));
            (d.boost, d.cooperate)
        };
        let both = (true, true);
        let neither = (false, false);
        assert_eq!(decide(8, Some(4), "2", true, "auto", "auto"), both);
        assert_eq!(decide(12, Some(6), "3", true, "0", "auto"), (false, true));
        assert_eq!(decide(8, Some(4), "2", true, "auto", "0"), (true, false));
        assert_eq!(decide(8, Some(4), "2", false, "1", "1"), neither);
        assert_eq!(decide(8, Some(4), "3", true, "1", "1"), neither);
        assert_eq!(decide(8, None, "2", true, "1", "1"), neither);
        assert_eq!(decide(24, Some(12), "6", true, "1", "1"), neither);
    }

    #[test]
    fn restricted_process_recomputes_only_launcher_selected_counts() {
        assert_eq!(worker_override(6, Some("8"), Some("8")), None);
        assert_eq!(worker_override(12, Some("5"), Some("5")), None);
        assert_eq!(worker_override(20, Some("5"), Some("5")), Some("5"));
        assert_eq!(worker_override(6, Some("8"), None), Some("8"));
        assert_eq!(worker_override(12, Some("3"), Some("5")), Some("3"));
    }

    #[test]
    fn automatic_hybrid_budget_preserves_lead_reader_and_bounded_cooperation() {
        let p = Policy::choose(
            20,
            Some(6),
            true,
            settings(&[
                ("JAXE_DSTORAGE_WORKERS", "5"),
                ("JAXE_DSTORAGE_AUTO_WORKERS", "5"),
            ]),
        );
        let read = |slot, class, ms| p.read(slot, class, Duration::from_millis(ms));
        assert_eq!(
            read(0, 2, 7),
            Decision {
                boost: false,
                cooperate: false
            }
        );
        assert_eq!(
            read(0, 2, 8),
            Decision {
                boost: true,
                cooperate: true
            }
        );
        assert_eq!(
            read(1, 2, 8),
            Decision {
                boost: false,
                cooperate: true
            }
        );
        for class in [0, 1] {
            assert!(!read(0, class, 24).boost);
            assert_eq!(
                read(0, class, 25),
                Decision {
                    boost: true,
                    cooperate: false
                }
            );
        }
    }

    #[test]
    fn overrides_are_independent_and_auto_restores_detection() {
        let p = Policy::choose(
            6,
            Some(6),
            true,
            settings(&[
                ("JAXE_STREAM_FIFO", "0"),
                ("JAXE_STREAM_GUARD", "off"),
                ("JAXE_STREAM_COOPERATE", "Auto"),
                ("JAXE_DSTORAGE_WORKERS", "auto"),
            ]),
        );
        assert!(!p.fifo && !p.guard && p.cooperate);
        let p = Policy::choose(
            24,
            Some(12),
            true,
            settings(&[
                ("JAXE_STREAM_FIFO", "auto"),
                ("JAXE_STREAM_GUARD", "1"),
                ("JAXE_STREAM_COOPERATE", "0"),
            ]),
        );
        assert!(p.fifo && p.guard && !p.cooperate);
    }
}
