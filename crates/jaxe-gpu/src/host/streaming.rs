//! Experimental texture completion for camera and combat streaming bursts.
//! See docs/stream-bursts.md for attribution, activation and the A/B checks.

use super::{FastSet, ID3D12Resource, Interface};
use crate::texevents::{self, Hosted, SEND_GROUP};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static GROUPED: AtomicU64 = AtomicU64::new(0);
static DUPLICATES: AtomicU64 = AtomicU64::new(0);
static REMADE: AtomicU64 = AtomicU64::new(0);

/// Reused on the submitting thread. No resources are held across submissions.
#[derive(Default)]
pub(super) struct Scratch {
    handles: Vec<u64>,
    slots: Vec<u64>,
    seen: FastSet<usize>,
}

impl Scratch {
    /// The copy list has already executed on the graphics queue. Announce
    /// every exchange in order, even when a handle appears more than once.
    pub(super) fn publish(&mut self, number: u64, shows: &[(u64, Arc<Hosted>)]) {
        self.handles.clear();
        for group in shows.chunks(SEND_GROUP) {
            for (handle, hosted) in group {
                hosted.set_sent(number);
                self.handles.push(*handle);
            }
            texevents::publish_group(group);
            crate::mips::sent_group(&self.handles[self.handles.len() - group.len()..]);
        }
        if shows.len() > 1 {
            GROUPED.fetch_add(shows.len() as u64, Relaxed);
        }
    }

    /// All copies are now visible. A repeated handle can show only its final
    /// texture. Keep first-visit order. Remake reads the current slot record
    /// under the heap lock, never while holding the registry or mip lock.
    pub(super) fn remake(&mut self, mut visit: impl FnMut(u64)) {
        if self.handles.len() > 1 {
            self.seen.clear();
            self.handles.retain(|&h| self.seen.insert(h as usize));
        }
        for group in self.handles.chunks(SEND_GROUP) {
            texevents::slots_for_group(group, &mut self.slots);
            crate::mips::remade(self.slots.len() as u64);
            for &slot in &self.slots {
                visit(slot);
            }
            REMADE.fetch_add(self.slots.len() as u64, Relaxed);
        }
        self.handles.clear();
    }

    /// One strong COM reference per upload resource is enough until the
    /// original retirement fence. Each offset still gets its own copy.
    pub(super) fn unique_uploads(&mut self, buffers: &mut Vec<ID3D12Resource>) {
        let n = buffers.len();
        if n > 1 {
            self.seen.clear();
            buffers.retain(|buffer| self.seen.insert(buffer.as_raw() as usize));
            DUPLICATES.fetch_add((n - buffers.len()) as u64, Relaxed);
        }
    }
}

pub(super) fn report() {
    if crate::perf_flags::aim_streaming() {
        tracing::info!(
            grouped_handles = GROUPED.swap(0, Relaxed),
            redundant_upload_refs = DUPLICATES.swap(0, Relaxed),
            slots_remade = REMADE.swap(0, Relaxed),
            extended_passes = crate::descriptor::stage::EXTENDED_PASSES.swap(0, Relaxed),
            "stream burst work"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_completions_across_groups_keep_later_exchanges_pending_and_remake_once() {
        let mut scratch = Scratch::default();
        texevents::check_stream_publication(|shows| {
            scratch.publish(7, shows);
            let mut visits = Vec::new();
            scratch.remake(|slot| {
                // Descriptor remaking is allowed to re-enter the registry.
                let _ = texevents::slots_showing(shows[0].0);
                visits.push(slot);
            });
            visits
        });
    }

    #[test]
    #[ignore = "requires a gameplay D3D12 device"]
    fn interleaved_upload_references_survive_until_each_batches_retirement() {
        let host = super::super::host().expect("gameplay device");
        let make = || {
            let (buffer, _) = host
                .upload_buffer(crate::hostmem::Pool::Upload, 4096)
                .unwrap();
            // SAFETY: upload_buffer returned this mapped resource and no data was written.
            unsafe { buffer.Unmap(0, None) };
            buffer
        };
        let (a, b) = (make(), make());
        let mut first = vec![a.clone(), b.clone(), a.clone(), b.clone()];
        let mut second = vec![b.clone(), b, a];
        let mut scratch = Scratch::default();
        scratch.unique_uploads(&mut first);
        scratch.unique_uploads(&mut second);
        assert_eq!(first.len(), 2);
        assert_eq!(second.len(), 2);
        assert_eq!(first[0], second[1]);
        assert_eq!(first[1], second[0]);
        drop(first);
        // SAFETY: the next retirement batch still owns both live resources.
        for resource in second {
            assert!(unsafe { resource.GetDesc() }.Width >= 4096);
        }
    }
}

/// In one graphics copy batch, a second upload covering the exact same
/// origin, subresource and extent replaces the first. Keep both buffers
/// alive as usual. Never look through a copy, publication or batch boundary.
pub(super) fn next_upload<'a>(
    first: &crate::mips::Op,
    next: Option<&'a crate::mips::Op>,
) -> &'a [(u32, windows::Win32::Graphics::Direct3D12::D3D12_PLACED_SUBRESOURCE_FOOTPRINT)] {
    use crate::mips::Op;
    use crate::native_trials as trials;
    if trials::profile() {
        trials::UPLOAD_OPS.add(1);
    }
    match (first, next) {
        (Op::Upload { into: a, .. }, Some(Op::Upload { into: b, copies, .. }))
            if Arc::ptr_eq(a, b) => {
                if trials::profile() {
                    trials::SAME_TARGET.add(1);
                }
                copies
            }
        _ => &[],
    }
}
