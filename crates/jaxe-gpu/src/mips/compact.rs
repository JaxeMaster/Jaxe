// After bandaid's fork of larp (`larp-gpu` `mips.rs` and `texheap.rs`), GPL-3.0-or-later.
//! `JAXE_TEX_COMPACT=1`: while the card's use is past its target, the textures of the emptiest heaps
//! (`crate::texheap`) move into the free space of the others, so that those heaps empty and go back to the system. One
//! small texture keeps a heap: a drive on a 4 GB card had 360 of the heaps' 807 MB free, 1 GB past its budget.
//!
//! A move is an exchange as a change's ([`exchange`]): the handle shows a texture of the same levels from the drain on
//! that fills it by a copy on the card. A texture a change, an object of the title's or an override uses stays.

use super::*;
use crate::texheap::HeapUse;

/// With less free space in the heaps nothing moves: the title's next textures go there.
const LEAST_FREE: u64 = 96 << 20;
/// The most a look moves, and the frames between two searches of the handles for more.
const MOST_TEXTURES: usize = 32;
const MOST_BYTES: u64 = 8 << 20;
const SEARCH_EVERY: u64 = 60;

/// A texture to move out of `heap`: the store's name of it and the handles that show it.
struct Group {
    heap: u64,
    hosted: std::sync::Weak<Hosted>,
    name: Option<Name>,
    handles: Vec<u64>,
}

/// The compaction's thread's own: what is still to move, and the counts its line says.
#[derive(Default)]
struct Work {
    due: VecDeque<Group>,
    searched: u64,
    said: Option<std::time::Instant>,
    moved: u64,
    bytes: u64,
    refused: u64,
    left: u64,
    longest: std::time::Duration,
}

/// Said once a submission: has the thread look at the heaps every other frame.
pub(super) fn frame(frame: u64) {
    static LOOKED: AtomicU64 = AtomicU64::new(0);
    if !crate::texheap::compacting() || frame % 2 != 0 || LOOKED.swap(frame, Relaxed) == frame {
        return;
    }
    static WAKE: std::sync::OnceLock<std::sync::mpsc::SyncSender<()>> = std::sync::OnceLock::new();
    let wake = WAKE.get_or_init(|| {
        let (wake, woken) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new().name("jaxe-compaction".into()).spawn(move || {
            let mut work = Work::default();
            while woken.recv().is_ok() {
                work.look();
            }
        });
        if let Err(e) = thread {
            tracing::warn!(error = %e, "streamed textures' heaps: no thread for their compaction, none is done");
        }
        wake
    });
    // Full: the thread has a look to do already.
    let _ = wake.try_send(());
}

impl Work {
    fn look(&mut self) {
        // Also while nothing is to move: heaps that emptied go back in it.
        let mut heaps = crate::texheap::heaps();
        let past = crate::cardmem::figures().is_some_and(|f| f.used > f.target());
        if !past || TWINS_USED.load(std::sync::atomic::Ordering::Acquire) {
            self.due.clear();
            return;
        }
        let frame = crate::frame::current();
        if self.due.is_empty() && frame >= self.searched + SEARCH_EVERY {
            self.searched = frame;
            self.say(&heaps);
            let picked = emptiest(&mut heaps);
            if !picked.is_empty() {
                let began = std::time::Instant::now();
                let (due, left) = with_mips(|m| found(m, &picked));
                self.longest = self.longest.max(began.elapsed());
                self.due = due.into();
                self.left += left;
            }
        }
        self.move_due();
    }

    fn move_due(&mut self) {
        let Some(host) = crate::host::host() else { return };
        let (mut moves, mut bytes) = (Vec::new(), 0);
        while moves.len() < MOST_TEXTURES && bytes < MOST_BYTES {
            let Some(g) = self.due.pop_front() else { break };
            let Some(old) = g.hosted.upgrade() else { continue };
            let Some((texture, size)) = old.made().and_then(|t| crate::texheap::relocate(host, t)) else {
                // No room for it, so its heap stays: nothing more moves out of it.
                self.refused += 1;
                self.due.retain(|other| other.heap != g.heap);
                continue;
            };
            bytes += size;
            let new = old.moved(texture, size);
            moves.push((g, old, new, size));
        }
        if moves.is_empty() {
            return;
        }
        with_mips(|m| {
            for (g, old, new, size) in &moves {
                if movable(m, g, old) {
                    exchange_all(m, g, old, new);
                    self.moved += 1;
                    self.bytes += size;
                }
            }
        });
        // (The textures that go, go with `moves`, outside the handles' lock.)
    }

    fn say(&mut self, heaps: &[HeapUse]) {
        if self.said.is_some_and(|at| at.elapsed().as_secs() < 10) {
            return;
        }
        self.said = Some(std::time::Instant::now());
        tracing::info!(
            heaps = heaps.len(),
            free_mb = heaps.iter().map(free).sum::<u64>() >> 20,
            moved = self.moved,
            moved_mb = self.bytes >> 20,
            refused = self.refused,
            heaps_left = self.left,
            longest_search_us = self.longest.as_micros() as u64,
            "streamed textures' heaps: compaction since the start (JAXE_TEX_COMPACT; heaps_left: a quarter or more of \
             the heap could not move)"
        );
    }
}

fn free(h: &HeapUse) -> u64 {
    h.size.saturating_sub(h.taken)
}

/// The emptiest heaps whose textures fit three quarters of the free space of their pool's others.
fn emptiest(heaps: &mut [HeapUse]) -> Vec<HeapUse> {
    if heaps.iter().map(free).sum::<u64>() < LEAST_FREE {
        return Vec::new();
    }
    heaps.sort_by_key(|h| (h.pool, h.taken));
    let mut picked = Vec::new();
    for pool in heaps.chunk_by(|a, b| a.pool == b.pool) {
        let mut room: u64 = pool.iter().map(free).sum();
        let mut need = 0;
        for h in pool {
            room -= free(h);
            need += h.taken;
            if need > room / 4 * 3 {
                break;
            }
            picked.push(*h);
        }
    }
    picked
}

/// What moves out of `picked`, in its order, and how many of its heaps are left as they are: those of which a quarter
/// or more cannot move (a texture with no handle, one a change is making). The kept textures there are dropped.
// shortcut: every handle is looked at under their lock, slice it if `longest_search_us` shows in the frame times.
fn found(m: &mut Mips, picked: &[HeapUse]) -> (Vec<Group>, u64) {
    let at: HashMap<u64, usize> = picked.iter().enumerate().map(|(i, h)| (h.heap, i)).collect();
    let mut rest: Vec<u64> = picked.iter().map(|h| h.taken).collect();
    let store = &mut m.store;
    let kept: Vec<_> = store
        .kept
        .iter()
        .filter_map(|(&key, &name)| Some((key, name, *at.get(&store.by_name.get(&name)?.hosted.heap())?)))
        .collect();
    let frame = crate::frame::current();
    for (key, name, i) in kept {
        store.kept.remove(&key);
        rest[i] = rest[i].saturating_sub(store.dropped(name, frame).unwrap_or(0));
    }
    let mut groups: HashMap<*const Hosted, Group> = HashMap::new();
    for (index, slot) in m.slots.iter().enumerate() {
        let Some(r) = &slot.record else { continue };
        let Some((_, _, hosted)) = &r.shown else { continue };
        let heap = hosted.heap();
        if !at.contains_key(&heap) {
            continue;
        }
        let group = groups.entry(Arc::as_ptr(hosted)).or_insert_with(|| Group {
            heap,
            hosted: Arc::downgrade(hosted),
            name: r.shown_name,
            handles: Vec::new(),
        });
        group.handles.push(handle_of(index as u32, slot.generation));
    }
    let mut due = Vec::new();
    for g in groups.into_values() {
        if let Some(hosted) = g.hosted.upgrade()
            && movable(m, &g, &hosted)
        {
            let rest = &mut rest[at[&g.heap]];
            *rest = rest.saturating_sub(hosted.bytes().unwrap_or(0));
            due.push(g);
        }
    }
    let empties = |i: usize| rest[i] < picked[i].taken.div_ceil(4);
    due.retain(|g| empties(at[&g.heap]));
    due.sort_by_key(|g| at[&g.heap]);
    (due, (0..picked.len()).filter(|&i| !empties(i)).count() as u64)
}

/// Whether `g`'s handles, none of them changing, are all that uses its texture `hosted`, filled by now.
fn movable(m: &mut Mips, g: &Group, hosted: &Arc<Hosted>) -> bool {
    let users = match g.name {
        Some(name) => m.store.by_name.get(&name).map_or(0, |s| {
            if Arc::ptr_eq(&s.hosted, hosted) { s.users as usize } else { 0 }
        }),
        None => 1,
    };
    users == g.handles.len()
        && hosted.copied_before_any_reader()
        && g.handles.iter().all(|&handle| {
            record_in(&mut m.slots, handle).is_ok_and(|r| {
                r.changes.is_empty()
                    && r.shown.as_ref().is_some_and(|(_, _, shown)| Arc::ptr_eq(shown, hosted))
                    && r.loaded
                        .as_ref()
                        .is_none_or(|l| l.objects == 0 && l.sent && l.moved_from.is_none())
            })
        })
}

/// `new` takes `old`'s place at `g`'s handles and in the store, after its copy.
fn exchange_all(m: &mut Mips, g: &Group, old: &Arc<Hosted>, new: &Arc<Hosted>) {
    let mut ops = vec![Op::Copy {
        from: old.clone(),
        into: new.clone(),
        subresources: (0..subresources(old.desc())).map(|s| (s, s)).collect(),
    }];
    for &handle in &g.handles {
        let Ok(r) = record_in(&mut m.slots, handle) else { continue };
        let Some((first, shape, _)) = r.shown.clone() else { continue };
        exchange(handle, r, first, shape.clone(), new.clone(), std::mem::take(&mut ops));
        r.shown = Some((first, shape, new.clone()));
        if let Some(l) = r.loaded.as_mut() {
            l.moved_from = Some(old.clone());
        }
    }
    if let Some(s) = g.name.and_then(|name| m.store.by_name.get_mut(&name)) {
        s.hosted = new.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heaps_picked_fit_the_free_space_of_their_pools_others() {
        let heap = |pool, heap, taken_mb: u64| HeapUse { heap, size: 32 << 20, taken: taken_mb << 20, pool };
        let picked = |heaps: &[HeapUse]| -> Vec<u64> {
            emptiest(&mut heaps.to_vec()).iter().map(|h| h.heap).collect()
        };
        // 82 MB free: the title's next textures go there.
        let pool = [heap(0, 1, 9), heap(0, 2, 10), heap(0, 3, 1), heap(0, 4, 26)];
        assert!(picked(&pool).is_empty());
        // 10 MB fit the 28 free in heaps 2 and 4; with heap 2's they would be 20 in 6.
        let more = [pool.as_slice(), &[heap(1, 5, 2), heap(1, 6, 1)]].concat();
        assert_eq!(picked(&more), [3, 1, 6]);
        // One heap alone in its pool has nowhere to go.
        assert!(picked(&[heap(0, 1, 1), heap(1, 2, 1), heap(2, 3, 1), heap(3, 4, 1)]).is_empty());
    }
}
