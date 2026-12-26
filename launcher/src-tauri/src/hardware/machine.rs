//! The PC's hardware for the whole launcher: read once, and corrected by what the engine says.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::detect::{self, Readings};
use super::rebar::{self, Probe};
use super::{Gen, Hardware, Screen, probe, read};
use crate::settings::Settings;
use crate::text;
use crate::text::Text;

/// Windows usually answers in less than a second. Everything goes on without an answer after this time, as
/// `jaxe.ps1` goes on when a question fails.
const PATIENCE: Duration = Duration::from_secs(10);

/// `$classicHardware` and `$updatedHardware`: Classic keeps what Windows said, Updated follows the engine's reading.
#[derive(Clone, Default)]
struct Known {
    classic: Arc<Hardware>,
    updated: Arc<Hardware>,
}

impl Known {
    fn new(hardware: Hardware) -> Self {
        let read = Arc::new(hardware);
        Self {
            classic: read.clone(),
            updated: read,
        }
    }

    /// Whether the engine said something new.
    fn correct(&mut self, probe: &Probe) -> bool {
        let corrected = rebar::correct(&self.updated, probe);
        let new = corrected.is_some();
        if let Some(hardware) = corrected {
            self.updated = Arc::new(hardware);
        }
        new
    }
}

#[derive(Default)]
struct Reading {
    known: Option<Known>,
    /// When Windows was asked.
    since: Option<Instant>,
    /// Somebody went on without an answer.
    missed: bool,
    /// What the engine said before Windows did.
    early: Vec<Probe>,
}

/// Shared with the thread that asks Windows. The lock is never held while it does.
#[derive(Default)]
struct Shared {
    now: Mutex<Reading>,
    arrived: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Reading> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn arrive(&self, hardware: Hardware) {
        let mut now = self.lock();
        if now.known.is_none() {
            let mut known = Known::new(hardware);
            for probe in std::mem::take(&mut now.early) {
                known.correct(&probe);
            }
            now.known = Some(known);
        }
        self.arrived.notify_all();
    }
}

pub struct Machine {
    shared: Arc<Shared>,
    source: fn() -> Readings,
    patience: Duration,
    /// `-Rx6700Test`: an AMD card counts as an RX 6700 XT.
    rx6700: bool,
    display: Mutex<Option<(Screen, bool)>>,
    pub(super) check: probe::Check,
    /// Held while facts are put together and sent, so that an older one never comes last.
    pub(super) showing: Mutex<()>,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Machine {
    pub fn new(rx6700: bool) -> Self {
        Self {
            shared: Arc::default(),
            source: read::readings,
            patience: PATIENCE,
            rx6700,
            display: Mutex::default(),
            check: probe::Check::default(),
            showing: Mutex::default(),
        }
    }

    /// Asks Windows, once, on a thread of its own. Returns when that was.
    fn ask(&self, now: &mut Reading) -> Instant {
        *now.since.get_or_insert_with(|| {
            let (shared, source, rx6700) = (self.shared.clone(), self.source, self.rx6700);
            thread::spawn(move || {
                let mut hardware = detect::hardware(&source());
                if rx6700 && hardware.is_amd {
                    hardware.generation = Gen::Rdna2;
                    hardware.vram_gb = 12;
                }
                shared.arrive(hardware);
            });
            Instant::now()
        })
    }

    fn known(&self) -> Known {
        let mut now = self.shared.lock();
        if now.known.is_none() {
            let left = self.patience.saturating_sub(self.ask(&mut now).elapsed());
            (now, _) = self
                .shared
                .arrived
                .wait_timeout_while(now, left, |now| now.known.is_none())
                .unwrap_or_else(PoisonError::into_inner);
            now.missed |= now.known.is_none();
        }
        now.known.clone().unwrap_or_default()
    }

    /// Waits for Windows' answer, however long that takes. True when it came so late that `get` said before that nothing
    /// is known, even when the answer is there by now.
    pub(super) fn read(&self) -> bool {
        let mut now = self.shared.lock();
        if now.known.is_none() {
            self.ask(&mut now);
            now = self
                .shared
                .arrived
                .wait_while(now, |now| now.known.is_none())
                .unwrap_or_else(PoisonError::into_inner);
        }
        now.missed
    }

    /// `$updatedHardware`: with the adapter the engine uses, once it said so. The first call waits for Windows. When
    /// that takes too long nothing is known, until the answer comes.
    pub fn get(&self) -> Arc<Hardware> {
        self.known().updated
    }

    /// Replaces it, for both kinds of rules: for tests.
    pub fn set(&self, hardware: Hardware) {
        self.shared.lock().known = Some(Known::new(hardware));
        self.shared.arrived.notify_all();
    }

    /// The engine's reading for the Updated rules. True when it said something new. One that comes before Windows'
    /// answer is kept for it.
    pub(super) fn correct(&self, probe: &Probe) -> bool {
        if self.rx6700 {
            return false;
        }
        let mut now = self.shared.lock();
        match &mut now.known {
            Some(known) => known.correct(probe),
            None => {
                now.early.push(probe.clone());
                false
            }
        }
    }

    /// `Initialize-ProfileHardware`: what the profile rules of these settings see, `$hw`.
    pub fn for_rules(&self, settings: &Settings) -> Hardware {
        let known = self.known();
        if settings.is("ProfileRules", "Classic") {
            let mut hardware = (*known.classic).clone();
            // Only Classic uses a capped reading, and only for compatibility.
            if let Some(gb) = hardware
                .classic_vram_gb
                .filter(|gb| *gb > 0 && !self.rx6700)
            {
                hardware.vram_gb = gb;
            }
            hardware
        } else {
            let mut hardware = (*known.updated).clone();
            hardware.classic_vram_gb = None;
            hardware
        }
    }

    /// `-Rx6700Test` needs an AMD GPU: what to say when there is none, or none is known. Can be asked at any time;
    /// the first question waits for Windows.
    pub fn test_problem(&self) -> Option<Text> {
        (self.rx6700 && !self.get().is_amd).then(|| text!("hardware.rx6700"))
    }

    pub fn screen(&self) -> Screen {
        self.display()
            .map_or_else(read::screen, |(screen, _)| screen)
    }

    /// Asked each time: the player can switch HDR on while the launcher is open.
    pub fn hdr(&self) -> bool {
        self.display().map_or_else(read::hdr, |(_, hdr)| hdr)
    }

    /// For tests: the screen and whether Windows has HDR on.
    pub fn set_display(&self, screen: Screen, hdr: bool) {
        *self.display.lock().unwrap_or_else(PoisonError::into_inner) = Some((screen, hdr));
    }

    fn display(&self) -> Option<(Screen, bool)> {
        *self.display.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The launcher closes: the GPU check ends with it.
    pub fn close(&self) {
        self.check.end();
    }
}

#[cfg(test)]
mod tests {
    use super::super::detect::Controller;
    use super::*;
    use crate::hardware::Adapter;
    use crate::ini::Document;

    const REPORT: &str = "JAXE_DXGI\tdiscrete\t1002:73DF\t12272\tyes\tAMD Radeon RX 6700 XT\n";

    fn rules(name: &str) -> Settings {
        Settings::read(&Document::parse(&format!("ProfileRules={name}\n")))
    }

    fn report() -> Probe {
        rebar::parse(REPORT, &text!("app.ok")).unwrap()
    }

    fn capped() -> Hardware {
        Hardware {
            gpu: "AMD Radeon RX 6700 XT".into(),
            generation: Gen::Rdna2,
            is_amd: true,
            classic_vram_gb: Some(4),
            ram_gb: 16,
            ..Hardware::default()
        }
    }

    fn card(name: &str) -> Readings {
        Readings {
            controllers: vec![Controller {
                adapter: Adapter {
                    name: name.into(),
                    ..Adapter::default()
                },
                memory: 2 << 30,
            }],
            threads: 8,
            ..Readings::default()
        }
    }

    #[test]
    fn only_the_classic_rules_see_a_capped_memory_size() {
        let machine = Machine::default();
        machine.set(capped());
        let classic = machine.for_rules(&rules("Classic"));
        assert_eq!((classic.vram_gb, classic.classic_vram_gb), (4, Some(4)));
        let updated = machine.for_rules(&rules("Updated"));
        assert_eq!((updated.vram_gb, updated.classic_vram_gb), (0, None));
    }

    #[test]
    fn the_engines_reading_changes_the_updated_rules_only() {
        let machine = Machine::default();
        machine.set(capped());
        assert!(machine.correct(&report()));
        assert!(!machine.correct(&report()), "nothing new the second time");
        assert_eq!(machine.get().vram_gb, 12);
        assert_eq!(machine.for_rules(&rules("Updated")).vram_gb, 12);
        assert_eq!(machine.for_rules(&rules("Classic")).vram_gb, 4);
    }

    #[test]
    fn a_windows_that_does_not_answer_holds_nothing_up_and_counts_when_it_does() {
        static STUCK: Mutex<()> = Mutex::new(());
        let machine = Machine {
            source: || {
                drop(STUCK.lock());
                card("AMD Radeon RX 6600")
            },
            patience: Duration::from_millis(60),
            ..Machine::default()
        };
        let stuck = STUCK.lock().unwrap();
        assert_eq!(
            *machine.get(),
            Hardware::default(),
            "after waiting a little"
        );
        let start = Instant::now();
        for _ in 0..100 {
            machine.get();
        }
        assert!(start.elapsed() < Duration::from_millis(60), "only once");
        assert!(!machine.correct(&report()), "kept for later");

        thread::scope(|scope| {
            let late = scope.spawn(|| machine.read());
            drop(stuck);
            assert!(
                late.join().unwrap(),
                "others were told that nothing is known"
            );
        });
        assert!(machine.read(), "who asks after the answer is told as well");
        let now = machine.get();
        assert_eq!(
            (now.vram_gb, now.threads),
            (12, 8),
            "the engine's and Windows'"
        );
        assert_eq!(
            machine.for_rules(&rules("Classic")).gpu,
            "AMD Radeon RX 6600"
        );
    }

    #[test]
    fn an_answer_just_after_the_waiting_is_still_told_as_late() {
        static STUCK: Mutex<()> = Mutex::new(());
        let machine = Machine {
            source: || {
                drop(STUCK.lock());
                card("AMD Radeon RX 6600")
            },
            patience: Duration::from_millis(20),
            ..Machine::default()
        };
        let stuck = STUCK.lock().unwrap();
        assert_eq!(*machine.get(), Hardware::default());
        drop(stuck);
        // It is there before anybody waits for it again.
        while machine.shared.lock().known.is_none() {
            thread::yield_now();
        }
        assert!(machine.read());
    }

    #[test]
    fn windows_is_asked_once_and_everybody_waits_for_the_answer() {
        static ASKED: Mutex<u32> = Mutex::new(0);
        let machine = Machine {
            source: || {
                *ASKED.lock().unwrap() += 1;
                thread::sleep(Duration::from_millis(50));
                card("NVIDIA GeForce RTX 4060")
            },
            ..Machine::default()
        };
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| assert_eq!(machine.get().vram_gb, 2));
            }
        });
        assert!(!machine.read(), "in time");
        assert_eq!(*ASKED.lock().unwrap(), 1);
    }

    #[test]
    fn the_rx_6700_test_mode_needs_an_amd_card() {
        let with = |source| Machine {
            source,
            ..Machine::new(true)
        };
        let other = with(|| card("NVIDIA GeForce RTX 4060"));
        assert_eq!(other.test_problem(), Some(text!("hardware.rx6700")));
        let amd = with(|| card("AMD Radeon RX 9070 XT"));
        assert_eq!(amd.test_problem(), None);
        assert_eq!((amd.get().generation, amd.get().vram_gb), (Gen::Rdna2, 12));
        assert!(!amd.correct(&report()));
        assert_eq!(Machine::default().test_problem(), None);
    }
}
