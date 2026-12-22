//! The figures that are read from the system and from the host's own books a few times a second.

use jaxe_core::hud::Level;

use crate::d3d12x::{accounts, usage};
use crate::um::Origin;
use crate::vk::context::VkContext;

use super::layout::{Stats, Upscaler};

#[derive(Default)]
pub(super) struct Sampler {
    cpu: accounts::CpuSampler,
    /// When the process's processor time was last read, and what it was, in seconds.
    last_cpu: Option<(std::time::Instant, f64)>,
}

impl Sampler {
    pub(super) fn gather(
        &mut self,
        ctx: &VkContext,
        output: (u32, u32),
        hdr: bool,
        level: Level,
    ) -> Stats {
        if level == Level::Mini {
            // Its line is the frame times alone: nothing is read.
            *self = Self::default();
            return Stats::default();
        }
        let mut stats = Stats {
            output,
            hdr,
            // "AMD Radeon RX 9070 XT (RADV GFX1201)": the driver's part does not fit the panel.
            adapter: ctx
                .device_name
                .split(" (")
                .next()
                .unwrap_or_default()
                .to_string(),
            ..Stats::default()
        };
        if level == Level::Full {
            stats.allocated = usage::by_use();
            stats.cpu = self.cpu.read();
        } else {
            self.cpu = accounts::CpuSampler::default();
        }
        let used = process_seconds();
        if let Some((at, before)) = self.last_cpu.replace((std::time::Instant::now(), used)) {
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
            stats.cpu_percent = Some(((used - before) * 100.0 / at.elapsed().as_secs_f64().max(0.001) / cores) as f32);
        }
        stats.session_s = session_seconds();
        stats.anti_lag = crate::vk::anti_lag::running();
        stats.logged = jaxe_core::hud::LOGGED.each_ref().map(|n| n.load(std::sync::atomic::Ordering::Relaxed)).into();
        (stats.ram_total, stats.ram_available) = system_memory();
        let appearance = super::appearance();
        stats.ray_tracing = appearance.ray_tracing;
        stats.build = appearance.build;
        stats.upscaler_configured = appearance.upscaler;
        stats.upscaler = upscaling(crate::upscaler::runs(), crate::d3d12x::discard_zero::sizes());
        stats.frame_generation = crate::upscaler::frame_generation().map(|runs| (runs.name, runs.note));
        stats.ram_used = accounts::process_rss().total.unwrap_or(0);
        if level >= Level::Frame {
            let by_origin = crate::um::accounts();
            let card = |origin: Origin| {
                crate::um::ORIGINS
                    .iter()
                    .position(|&o| o == origin)
                    .map_or(0, |i| by_origin[i].card)
            };
            stats.vram_parts = [
                card(Origin::Images),
                card(Origin::TitleCommitted)
                    + card(Origin::TitlePages)
                    + card(Origin::TitleResources),
                card(Origin::Ours),
            ];
        }
        let Some(pdev) = ctx.host().pci_pdev.as_deref() else {
            return stats;
        };
        let card = accounts::refresh_budget();
        (stats.vram_used, stats.vram_total) = (card.vram_used, card.vram_total);
        stats.evicted = card.evicted_vram;
        if let Some(s) = accounts::sensors(pdev) {
            stats.card_busy_percent = s.busy.and_then(|n| n.try_into().ok());
            stats.card_power_w = s.microwatts.map(|uw| uw as f32 / 1e6);
            stats.card_celsius = s.celsius.and_then(|n| n.try_into().ok());
            stats.card_mhz = s.mhz.map(|mhz| mhz as u32);
        }
        stats
    }
}

/// The processor time this process has used, all threads together.
fn process_seconds() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: fills a timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) };
    t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
}

/// How long this process has run.
fn session_seconds() -> u64 {
    static STARTED: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: fills a timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut t) };
    let now = t.tv_sec as f64;
    let started = STARTED.get_or_init(|| {
        // The start is the stat line's 22nd field, in clock ticks since boot; the 20th after the name's bracket.
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
        let ticks = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(19)?.parse::<f64>().ok());
        // SAFETY: reads a constant of the system.
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
        ticks.map_or(now, |ticks| ticks / hz)
    });
    (now - started).max(0.0) as u64
}

/// The PC's memory, all of it and what is available, in bytes; 0 where not known.
fn system_memory() -> (u64, u64) {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let of = |name: &str| {
        let line = info.lines().find_map(|line| line.strip_prefix(name))?;
        line.split_whitespace().next()?.parse::<u64>().ok()
    };
    (of("MemTotal:").unwrap_or(0) * 1024, of("MemAvailable:").unwrap_or(0) * 1024)
}

/// The upscaler line and its sizes. A library's upscaler names itself; without one, the sizes the title's own
/// upscaler published name it: "Native" where it renders at the output size, "TAAU" below it. Nothing is known
/// before the first upscaling.
fn upscaling(runs: Option<crate::upscaler::Runs>, (render, output): ((u32, u32), (u32, u32))) -> Option<Upscaler> {
    let render = if output.0 > 0 { render } else { (0, 0) };
    match runs {
        Some(runs) => Some(Upscaler { name: runs.name, note: runs.note, render, output }),
        None if render.0 > 0 => {
            let note = if render == output { "Native" } else { "TAAU" };
            Some(Upscaler { name: "Game's own".into(), note: note.into(), render, output })
        }
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::upscaling;
    use crate::upscaler::Runs;

    #[test]
    fn the_titles_own_upscaler_is_named_from_its_sizes_and_a_librarys_names_itself() {
        let fsr = || Some(Runs { name: "FSR 4.1.2".into(), note: "Quality".into() });
        let line = |runs, sizes| upscaling(runs, sizes).map(|u| (u.name, u.note, u.render, u.output));
        let (qhd, uhd) = ((2560, 1440), (3840, 2160));
        assert_eq!(line(fsr(), (qhd, uhd)), Some(("FSR 4.1.2".into(), "Quality".into(), qhd, uhd)));
        // Before its first dispatch a library is named without sizes.
        assert_eq!(line(fsr(), ((0, 0), (0, 0))), Some(("FSR 4.1.2".into(), "Quality".into(), (0, 0), (0, 0))));
        assert_eq!(line(None, (qhd, uhd)), Some(("Game's own".into(), "TAAU".into(), qhd, uhd)));
        assert_eq!(line(None, (qhd, qhd)), Some(("Game's own".into(), "Native".into(), qhd, qhd)));
        assert_eq!(line(None, ((0, 0), (0, 0))), None);
        assert_eq!(line(None, (qhd, (0, 0))), None);
    }
}
