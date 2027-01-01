//! Optional diagnostic. Observe the actual native component after the
//! scheduler sorts the list, without relying on the input index or phase.
use super::{Event, Runtime, field};
use std::cell::RefCell;

#[derive(Default)]
struct Totals {
    passes: u64,
    items: u64,
    views: u64,
    distant: [u64; 8],
    outside: u64,
    protected: [u64; 4],
    requested: u64,
    accepted: u64,
    applied: u64,
    missing: u64,
    periods: [u64; 5],
}

thread_local! {
    static TOTALS: RefCell<Totals> = RefCell::default();
}

#[derive(Default)]
pub(super) struct Pass {
    items: usize,
    views: bool,
    distant: [u32; 8],
    outside: u32,
    protected: [u32; 4],
    // Nothing from this vector survives the assignment call.
    requests: Vec<(u32, u8)>,
}

impl Pass {
    pub(super) fn begin() -> Option<Self> {
        super::super::profile::enabled().then(Self::default)
    }

    pub(super) fn record(&mut self, event: Event) {
        match event {
            Event::Inspected(n) => self.items = n,
            Event::Camera(ok) => self.views = ok,
            Event::Distant(bits) => self.distant[usize::from(bits)] += 1,
            Event::Outside => self.outside += 1,
            Event::Protected(reason) => self.protected[reason as usize] += 1,
            Event::Adjusted { id, period } => self.requests.push((id, period)),
        }
    }

    // SAFETY: the title still holds the component registry for this pass.
    pub(super) unsafe fn finish(self, rt: &Runtime) {
        TOTALS.with_borrow_mut(|totals| {
            let first = totals.requested == 0 && !self.requests.is_empty();
            totals.passes += 1;
            totals.items += self.items as u64;
            totals.views += u64::from(self.views);
            totals.outside += u64::from(self.outside);
            for (counter, value) in totals.protected.iter_mut().zip(self.protected) {
                *counter += u64::from(value);
            }
            for (counter, value) in totals.distant.iter_mut().zip(self.distant) {
                *counter += u64::from(value);
            }
            for (id, wanted) in self.requests {
                totals.requested += 1;
                let Some((accepted, applied)) = (unsafe { periods(rt, id) }) else {
                    totals.missing += 1;
                    continue;
                };
                totals.accepted += u64::from(accepted == wanted);
                if accepted == wanted && applied == wanted {
                    totals.applied += 1;
                    totals.periods[usize::from(wanted)] += 1;
                }
            }
            if first || totals.passes == 1 || totals.passes % 128 == 0 {
                tracing::info!(
                    passes = totals.passes, items = totals.items, views = totals.views,
                    distant = ?totals.distant, outside = totals.outside,
                    protected = ?totals.protected,
                    requested = totals.requested, accepted = totals.accepted,
                    applied = totals.applied, periods = ?totals.periods,
                    missing = totals.missing,
                    "fast simulation: background schedule"
                );
            }
        });
    }
}

// SAFETY: the checked original assignment and its caller resolve the same
// live handle, six slots per kind. Reject sentinel and out-of-range slots.
pub(in crate::fast_sim) unsafe fn periods(rt: &Runtime, id: u32) -> Option<(u8, u8)> {
    unsafe {
        let lookup: unsafe extern "system" fn(u32) -> *const u8 =
            std::mem::transmute(rt.base + rt.sites.schedule_lookup);
        let data = lookup(id);
        let kind = *((rt.base + rt.sites.schedule_kind) as *const u8);
        if data.is_null() || kind >= 22 {
            return None;
        }
        for i in 0..6 {
            let slot = field::<u8>(data, 0x18 + 6 * usize::from(kind) + i);
            if slot == 30 {
                continue;
            }
            if slot > 30 {
                return None;
            }
            let component = field::<*const u8>(data, 0xa0 + 8 * usize::from(slot));
            if component.is_null() {
                return None;
            }
            return Some((field(component, 0x115), field(component, 0x114)));
        }
    }
    None
}
