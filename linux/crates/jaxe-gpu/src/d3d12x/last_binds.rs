//! A fetch fault (`SQC (inst)`) names no work; these are the candidates.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Weak};

use jaxe_probe::Mutex;

const SLOTS: usize = 16;
const CLOSES: usize = 4;
const TOLD: usize = 32;
const RECORDING: u64 = u64::MAX;

#[derive(Default)]
struct Slot {
    position: AtomicUsize,
    handle: AtomicU64,
    at: AtomicU64,
    ids: [AtomicU64; 2],
}

#[derive(Default)]
pub(crate) struct Binds {
    slots: [Slot; SLOTS],
    next: AtomicUsize,
    recording: AtomicU64,
    closes: [[AtomicU64; 2]; CLOSES],
}

static LISTS: Mutex<Vec<Weak<Binds>>> = Mutex::new(Vec::new());

impl Binds {
    pub(crate) fn kept() -> Arc<Self> {
        let binds = Arc::new(Self::default());
        let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
        if lists.len().is_power_of_two() {
            lists.retain(|l| l.strong_count() > 0);
        }
        lists.push(Arc::downgrade(&binds));
        binds
    }

    pub(crate) fn began(&self) {
        self.recording.store(self.recording.load(Relaxed) + 1, Relaxed);
    }

    /// `handle` has its top bit clear: it carries `graphics` in the slot.
    pub(crate) fn bound(&self, handle: u64, graphics: bool, draws: u64, ids: [u32; 4]) {
        let n = self.next.load(Relaxed);
        let slot = &self.slots[n % SLOTS];
        slot.position.store(n, Relaxed);
        slot.handle.store(handle | u64::from(graphics) << 63, Release);
        slot.at.store(self.recording.load(Relaxed) << 32 | draws.min(u64::from(u32::MAX)), Release);
        slot.ids[0].store(u64::from(ids[0]) | u64::from(ids[1]) << 32, Release);
        slot.ids[1].store(u64::from(ids[2]) | u64::from(ids[3]) << 32, Release);
        self.next.store(n + 1, Release);
    }

    pub(crate) fn closed(&self, seq: u64) {
        let recording = self.recording.load(Relaxed);
        let close = &self.closes[recording as usize % CLOSES];
        close[0].store(RECORDING, Relaxed);
        close[1].store(seq, Release);
        close[0].store(recording, Release);
    }

    fn close_of(&self, recording: u64) -> Option<u64> {
        let close = &self.closes[recording as usize % CLOSES];
        if close[0].load(Acquire) == recording {
            let seq = close[1].load(Acquire);
            return (close[0].load(Acquire) == recording).then_some(seq);
        }
        (recording == self.recording.load(Relaxed)).then_some(RECORDING)
    }

    fn recent(&self, list: usize, out: &mut Vec<Recent>) {
        let end = self.next.load(Acquire);
        for back in 0..end.min(SLOTS) {
            let position = end - 1 - back;
            let s = &self.slots[position % SLOTS];
            let handle = s.handle.load(Acquire);
            let at = s.at.load(Acquire);
            let (a, b) = (s.ids[0].load(Acquire), s.ids[1].load(Acquire));
            if s.position.load(Relaxed) != position {
                break;
            }
            let Some(closed) = self.close_of(at >> 32) else {
                continue;
            };
            out.push(Recent {
                closed,
                list,
                back,
                handle: handle & !(1 << 63),
                graphics: handle >> 63 != 0,
                draws: at & u64::from(u32::MAX),
                ids: [a as u32, (a >> 32) as u32, b as u32, (b >> 32) as u32],
            });
        }
    }
}

struct Recent {
    closed: u64,
    list: usize,
    back: usize,
    handle: u64,
    graphics: bool,
    draws: u64,
    ids: [u32; 4],
}

pub(crate) fn at_crash() -> Option<String> {
    let lists = LISTS.try_lock().ok()?.iter().filter_map(Weak::upgrade).collect();
    summary(&newest(lists), &Default::default())
}

pub(crate) fn tell(why: &str) -> Vec<jaxe_core::diagnostics::gpu::Bind> {
    let lists = LISTS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(Weak::upgrade).collect();
    let mut binds = newest(lists);
    let unfinished = super::sync::unconfirmed_closes();
    binds.sort_by_key(|b| (b.closed == RECORDING, !unfinished.contains_key(&b.closed)));
    if let Some(text) = summary(&binds, &unfinished) {
        tracing::error!(why, "device fault: {text}");
    }
    binds
        .iter()
        .take(TOLD.min(jaxe_core::diagnostics::gpu::BINDS))
        .map(|b| jaxe_core::diagnostics::gpu::Bind {
            graphics: b.graphics,
            list: b.list.min(usize::from(u16::MAX)) as u16,
            recording: b.closed == RECORDING,
            unconfirmed_lanes: unfinished.get(&b.closed).copied(),
            draws: b.draws as u32,
            programs: b.ids,
        })
        .collect()
}

fn newest(lists: Vec<Arc<Binds>>) -> Vec<Recent> {
    let mut binds = Vec::new();
    for (list, held) in lists.into_iter().enumerate() {
        held.recent(list, &mut binds);
    }
    binds.sort_unstable_by(|a, b| b.closed.cmp(&a.closed).then(a.list.cmp(&b.list)).then(a.back.cmp(&b.back)));
    binds
}

fn summary(binds: &[Recent], unfinished: &std::collections::HashMap<u64, u16>) -> Option<String> {
    if binds.is_empty() {
        return None;
    }
    let mut text = String::new();
    for b in binds.iter().take(TOLD) {
        let ids: Vec<String> = b.ids.iter().filter(|i| **i != 0).map(|i| format!("{i:08x}")).collect();
        let closed = if b.closed == RECORDING {
            "recording".to_owned()
        } else if let Some(mask) = unfinished.get(&b.closed) {
            format!("submitted {}, completion unknown on lane mask {mask:#x}", b.closed)
        } else {
            format!("closed {}", b.closed)
        };
        text.push_str(&format!(
            "\n  {} {:#x} in list {} ({closed}) after {} of its draws: programs {}",
            if b.graphics { "graphics" } else { "compute " },
            b.handle,
            b.list,
            b.draws,
            ids.join("/")
        ));
    }
    Some(format!(
        "showing {} of {} recent stage object binds:{text}",
        binds.len().min(TOLD),
        binds.len()
    ))
}
