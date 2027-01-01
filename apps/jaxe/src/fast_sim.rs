//! Experimental scheduling for the existing update thread and workers.
//! Inspired by PengVIn (868b0c82) and Darner Native #1246. The native
//! callbacks still run once each. The title still owns its clock,
//! job graph, population budget and final assignment of work across frames.

mod background;
mod dispatch;
#[cfg(feature = "bench")]
mod profile;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result};
use jaxe_game::hooks::{CallSite, Simulation};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Once, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Jobs,
    Background,
    Combined,
}

impl Mode {
    fn parse(value: Option<&str>, coop: bool) -> Option<Self> {
        if coop {
            return None;
        }
        match value? {
            "jobs" => Some(Self::Jobs),
            "background" => Some(Self::Background),
            "1" => Some(Self::Combined),
            _ => None,
        }
    }
}

struct Runtime {
    base: usize,
    sites: Simulation,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

// Verify the native decision, both optional component layouts, the state
// lookup and its conditional use. None of these routines run on our behalf.
const PED_CHECKS: [(usize, &str); 5] = [
    (
        0x62,
        "4f7ab429f70a2de03fcbfc62f4986095a2e0c45b9d6a969234419c512e4fa5e4",
    ),
    (
        0x4b,
        "af167b2ff62ff0cf1d3548e59ac8be5f22d13fb7accd304cc36650db136c8352",
    ),
    (
        0x4b,
        "2a2df2284ddb9ba12972f2eb432e1c79be20d8d650b881c3fb99f147052bc5c9",
    ),
    (
        0x24,
        "347354059c89051421d3291a61c2063e70aa3e0644c5151e110e61726f31b404",
    ),
    (
        0x49,
        "d90332db803bc17f7a2137ead88d9d28807f2ad96f76a22db311fc1fed25d82d",
    ),
];

// The native drain takes this pair, claims one index at a time and
// dispatches from a separate, stable table. It retains neither pointer.
#[repr(C)]
struct Queue {
    next: AtomicU32,
    end: u32,
}

// Leave the short tail on the real queue, including the native terminal
// increment for every worker. Never reserve past the end, even with other
// callers draining one item at a time. No job completion depends on next.
fn reserve(queue: &Queue) -> Option<Queue> {
    let mut start = queue.next.load(Relaxed);
    loop {
        let left = queue.end.saturating_sub(start);
        if left < 32 {
            return None;
        }
        let end = start + (left / 16).min(8);
        match queue.next.compare_exchange_weak(
            start,
            end,
            std::sync::atomic::Ordering::AcqRel,
            Relaxed,
        ) {
            Ok(_) => {
                return Some(Queue {
                    next: AtomicU32::new(start),
                    end,
                });
            }
            Err(actual) => start = actual,
        }
    }
}

fn drain_batches(queue: &Queue, mut native: impl FnMut(&Queue)) {
    while let Some(local) = reserve(queue) {
        native(&local);
    }
    native(queue);
}

unsafe extern "system" fn worker(queue: *const Queue) {
    let rt = RUNTIME.get().expect("installed before title execution");
    // SAFETY: both checked calls take this aligned cursor and immutable end.
    unsafe { worker_in(rt, &*queue) };
}

unsafe fn worker_in(rt: &Runtime, queue: &Queue) {
    // SAFETY: original checked drain, callable with any owned subrange.
    let native: unsafe extern "system" fn(*const Queue) =
        unsafe { std::mem::transmute(rt.base + rt.sites.drain) };
    drain_batches(queue, |batch| {
        if std::ptr::eq(batch, queue) {
            // SAFETY: every worker drains the shared tail exactly once,
            // including the native terminal increment.
            unsafe { native(queue) };
            return;
        }
        // SAFETY: this worker owns the entire batch. Calls are synchronous.
        let direct = || unsafe { dispatch::claimed(rt, batch, |call| call.invoke()) };
        #[cfg(feature = "bench")]
        let next = if profile::sample_batch() {
            unsafe { profile::batch(rt, batch) }
        } else {
            direct()
        };
        #[cfg(not(feature = "bench"))]
        let next = direct();
        if next == batch.end {
            static FIRST: Once = Once::new();
            FIRST.call_once(|| tracing::info!("fast simulation: first work batch dispatched"));
            return;
        }
        static FALLBACK: Once = Once::new();
        FALLBACK.call_once(|| tracing::info!("fast simulation: native batch suffix"));
        batch.next.store(next, Relaxed);
        // SAFETY: no other worker sees this private cursor.
        unsafe { native(batch) };
    });
}

impl Runtime {
    // SAFETY: caller provides the intact, mapped image for the selected table.
    unsafe fn matches(&self, size: usize, mode: Mode) -> bool {
        let s = self.sites;
        let fits = |at: usize, bytes: usize| at.checked_add(bytes).is_some_and(|end| end <= size);
        let matches = |at: usize, len: usize, expected: &str| {
            fits(at, len) && {
                // SAFETY: identified code region in the live image, bounds checked above.
                let code =
                    unsafe { std::slice::from_raw_parts((self.base + at) as *const u8, len) };
                blake3::hash(code).to_hex().as_str() == expected
            }
        };
        let call = |site: CallSite, target: usize| {
            fits(site.rva, 5)
                && jaxe_loader::callhook::is_call_to(&site.bytes, site.rva, target)
                // SAFETY: checked five-byte call within the image.
                && unsafe { ((self.base + site.rva) as *const [u8; 5]).read() } == site.bytes
        };
        let jobs = mode == Mode::Background
            || (s.text_start < s.text_end
                && s.text_end <= size
                && fits(s.entries_ptr, size_of::<usize>())
                && fits(s.worker_argument, size_of::<u32>())
                && fits(s.entries, s.entry_count as usize * dispatch::STRIDE)
                && s.workers.iter().all(|&site| call(site, s.drain))
                && matches(
                    s.drain,
                    0xcd,
                    "45f47cb8dab55d69db4cbedb32a0707c35425df3fa9306bf026103bbe8940e01",
                ));
        jobs && (mode == Mode::Jobs
            || (call(s.assignment, s.assign)
                && fits(s.schedule_kind, 1)
                && matches(
                    s.schedule_lookup,
                    0x97,
                    "da1d91b7df154ea0cba3dd2e53974a0d9595eb9c858475b5346da9c6c5806d6c",
                )
                && fits(s.ped_pool, 0x38)
                && s.ped_checks.into_iter().zip(PED_CHECKS).all(|(at, (len, hash))| matches(at, len, hash))
                && [s.player, s.groups, s.real_step, s.clock, s.ped_states, s.ped_context]
                    .iter()
                    .all(|&at| fits(at, 8))
                // Include blocks after the first return in both assignment
                // and group lookup. The live scheduler branches to them.
                && matches(
                    s.assign,
                    0x58c,
                    "59b0d67339201652b8058b19177cea22141d24c5631769124ae5569be30e1183",
                )
                && matches(
                    s.ped_data,
                    0x4b,
                    "bc7112e28a700645c1f575a9e0a076650def43900f16fad7897e014ae489f2f2",
                )
                && matches(
                    s.group_lookup,
                    0x145,
                    "1a3eef293eaea2056edc964f213bf414d5671a79f5c365f66966dccaf7ebb6cb",
                )))
    }
}

fn wire(
    mode: Mode,
    s: Simulation,
    mut place: impl FnMut(CallSite, usize) -> Result<()>,
) -> Result<()> {
    if mode != Mode::Background {
        for site in s.workers {
            place(site, worker as *const () as usize)?;
        }
    }
    if mode != Mode::Jobs {
        place(s.assignment, background::assign as *const () as usize)?;
    }
    Ok(())
}

/// # Safety
/// The image identified by hash must be mapped at base for size bytes.
/// Install before any title thread or callback starts.
pub unsafe fn install(hash: &str, base: usize, size: usize) -> Result<()> {
    let Ok(requested) = std::env::var("JAXE_FAST_SIM") else {
        return Ok(());
    };
    // The co-op shell has resolved both saved settings and overrides by
    // now. Standby can become a multiplayer session without a restart.
    let Some(mode) = Mode::parse(Some(&requested), jaxe_coop::on()) else {
        if !matches!(requested.as_str(), "0" | "off" | "") {
            tracing::warn!(
                "fast simulation: invalid mode or co-op active, using normal scheduling"
            );
        }
        return Ok(());
    };
    // SAFETY: forwarded from install.
    unsafe { install_mode(hash, base, size, mode) }
}

unsafe fn install_mode(hash: &str, base: usize, size: usize, mode: Mode) -> Result<()> {
    let Some(sites) = jaxe_game::hooks::hooks(hash).and_then(|h| h.simulation) else {
        tracing::warn!("fast simulation: unsupported image, using normal scheduling");
        return Ok(());
    };
    let rt = Runtime { base, sites };
    // SAFETY: the matching table comes from the original image hash.
    if !unsafe { rt.matches(size, mode) } {
        tracing::warn!(
            ?mode,
            "fast simulation: code mismatch, using normal scheduling"
        );
        return Ok(());
    }
    anyhow::ensure!(RUNTIME.set(rt).is_ok(), "simulation already installed");
    #[cfg(feature = "bench")]
    profile::init();
    wire(mode, sites, |site, hook| {
        // SAFETY: all requested sites and callees passed preflight. Each
        // replacement has the original ABI and remains live for this process.
        unsafe { jaxe_loader::call_site(base + site.rva, &site.bytes, hook) }
            .context("fast simulation installation failed, disable it and restart")
    })?;
    if mode != Mode::Jobs {
        // Request the render thread's normal viewport sample, even with
        // frame generation off. The scheduler only reads published copies.
        jaxe_gpu::dlssfg::watch_drive();
    }
    tracing::info!(?mode, "fast simulation: installed");
    Ok(())
}
