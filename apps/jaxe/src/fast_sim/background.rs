//! The game has already computed the available periods and their squared
//! score thresholds. Move a distant, unseen entity at most one band slower
//! for this assignment. Keep all phase selection, time accumulation, forced
//! updates and sorting in the original code. No cached entity pointers.

mod view;
use super::{RUNTIME, Runtime};
use std::mem::MaybeUninit;
use std::sync::Once;
use std::time::Instant;

#[cfg(feature = "bench")]
pub(super) mod probe;

// Monomorphize the normal path without per-entry diagnostic accounting.
#[cfg_attr(not(feature = "bench"), allow(dead_code))]
enum Event {
    Inspected(usize),
    Camera(bool),
    Distant(u8),
    Outside,
    Protected(Protection),
    Adjusted { id: u32, period: u8 },
}

enum Protection {
    Missing,
    Group,
    Deadline,
    Combat,
}

const PED: u8 = 3;
const VEHICLE: u8 = 2;
const PED_WIDTH: usize = 77;

fn ped_index(id: u32) -> Option<usize> {
    let index = (id & 0x1ffff) as usize;
    (id & 0x3e0000 == 0x60000 && index != 0x1ffff).then_some(index)
}

// The street captures only covered combinations of these three low bits.
// Unknown flags always retain the original interval.
fn observed(flags: u8) -> bool {
    matches!(flags, 0..=4 | 6 | 7)
}

#[repr(C)]
pub(super) struct List {
    pub capacity: u32,
    pub count: u32,
    pub items: *mut Item,
}

#[repr(C)]
pub(super) struct Item {
    pub entity: *const u8,
    pub metadata: MaybeUninit<[u8; 8]>,
    pub score: f32,
    pub phase: u8,
    pub visibility: u8,
    pub padding: MaybeUninit<[u8; 2]>,
}

const _: () = {
    assert!(size_of::<Item>() == 24);
    assert!(std::mem::offset_of!(Item, score) == 16);
    assert!(std::mem::offset_of!(Item, visibility) == 21);
};

struct Bands {
    thresholds: [f32; 3],
    periods: [u8; 4],
    count: usize,
}

impl Bands {
    // SAFETY: the manager is live throughout the assignment. Only active
    // bands are initialized. The first band's implicit threshold is zero.
    unsafe fn read(manager: *const u8) -> Option<Self> {
        let count = unsafe { field::<u32>(manager, 0xf4) } as usize;
        if !(2..=4).contains(&count) {
            return None;
        }
        let mut bands = Self {
            thresholds: [0.0; 3],
            periods: [0; 4],
            count,
        };
        for i in 0..count {
            let period = unsafe { field::<u8>(manager, 0x140 + i) };
            if period == 0 || (i > 0 && period <= bands.periods[i - 1]) {
                return None;
            }
            bands.periods[i] = period;
            if i > 0 {
                let score = unsafe { field::<f32>(manager, 0x120 + 4 * i) };
                if !score.is_finite() || score <= 0.0 || (i > 1 && score <= bands.thresholds[i - 2])
                {
                    return None;
                }
                bands.thresholds[i - 1] = score;
            }
        }
        Some(bands)
    }

    // Both thresholds and periods increase strictly. Nothing at or above
    // this score can move to a slower band under either interval cap.
    fn eligible_below(&self, step: f32) -> f32 {
        (1..self.count)
            .rev()
            .find(|&i| Self::allowed(self.periods[i], step))
            .map_or(0.0, |i| self.thresholds[i - 1])
    }

    fn allowed(frames: u8, step: f32) -> bool {
        frames <= 4 && f32::from(frames) * step <= 1.0 / 15.0
    }

    fn slower(&self, score: f32, step: f32) -> Option<(f32, u8)> {
        if !score.is_finite() || score <= 0.0 {
            return None;
        }
        let i = self.thresholds[..self.count - 1]
            .iter()
            .position(|&floor| score < floor)?;
        let frames = self.periods[i + 1];
        // Cap spacing at four frames or about 67 ms, whichever is shorter.
        Self::allowed(frames, step).then_some((self.thresholds[i], frames))
    }
}

/// # Safety
/// Caller must supply a live native record with an initialized field of T at offset.
unsafe fn field<T: Copy>(record: *const u8, offset: usize) -> T {
    unsafe { record.add(offset).cast::<T>().read_unaligned() }
}

// Same 32 m cells as the benchmark camera. Calculate the difference in
// cell space so crossing a sector boundary never looks like a teleport.
#[derive(Clone, Copy)]
#[repr(C)]
struct Position {
    local: [f32; 3],
    cell: [i16; 2],
}

impl Position {
    fn far_from(self, other: Self, radius: f32) -> bool {
        let delta = |i: usize| {
            self.local[i] - other.local[i]
                + 32.0 * (f32::from(self.cell[i]) - f32::from(other.cell[i]))
        };
        let (x, y, z) = (delta(0), delta(1), self.local[2] - other.local[2]);
        let squared = x * x + y * y + z * z;
        squared.is_finite() && squared >= radius * radius
    }
}

type PedData = unsafe extern "system" fn(u32) -> *const u8;
type Group = unsafe extern "system" fn(*const u8, u32) -> *const u8;

struct World<'a> {
    rt: &'a Runtime,
    slots: *const u16,
    player: *const u8,
    origin: Position,
    targets: [*const u8; 2],
    groups: *const u8,
    lookup: Group,
    ped: PedData,
    clock: u32,
    step: f32,
}

impl<'a> World<'a> {
    // SAFETY: only called inside the verified assignment pass. The player
    // and group registry are title-owned and borrowed for this call only.
    unsafe fn current(rt: &'a Runtime, step: f32) -> Option<Self> {
        let s = rt.sites;
        unsafe {
            let player = ((rt.base + s.player) as *const *const u8).read();
            if player.is_null() || field::<u8>(player, 0x30) != PED {
                return None;
            }
            let id = field(player, 0x9c);
            ped_index(id)?;
            // Validate the pool before even the first native lookup. The
            // lookup assumes the active index and descriptor tables exist.
            let pool = (rt.base + s.ped_pool) as *const u8;
            let slots = field::<*const u16>(pool, 0x20);
            if field::<u32>(pool, 0x14) as usize != PED_WIDTH
                || slots.is_null()
                || field::<*const u8>(pool, 0x30).is_null()
            {
                return None;
            }
            let ped: PedData = std::mem::transmute(rt.base + s.ped_data);
            let data = ped(id);
            if data.is_null() {
                return None;
            }
            let aim = field::<*const u8>(data, 0x10b0);
            let targets = if aim.is_null() {
                [std::ptr::null(); 2]
            } else {
                [field(aim, 0x4e0), field(aim, 0xf70)]
            };
            Some(Self {
                rt,
                slots,
                player,
                targets,
                ped,
                step,
                origin: field(player, 0x70),
                groups: ((rt.base + s.groups) as *const *const u8).read(),
                lookup: std::mem::transmute::<usize, Group>(rt.base + s.group_lookup),
                clock: ((rt.base + s.clock) as *const u32).read(),
            })
        }
    }

    // SAFETY: only for a live ped whose optional data lookup returned null.
    // The full native fallback may acquire locks and initialize thread state.
    // Recognize only the negative branch proven by empty component slots
    // and a clear state check. Never follow optional AI component pointers.
    unsafe fn empty_ped_slots(&self, index: usize) -> bool {
        let base = self.rt.base;
        let s = self.rt.sites;
        unsafe {
            // Same row the checked pedestrian lookup just used. A null
            // pointer alone cannot distinguish absence from invalid data.
            let row = self.slots.add(index * PED_WIDTH);
            if [0x33, 0x25, 0x46]
                .into_iter()
                .any(|i| row.add(i).read() != u16::MAX)
            {
                return false;
            }
            let context = ((base + s.ped_context) as *const *const u8).read();
            if context.is_null() {
                return false;
            }
            let mode = field::<*const u8>(context, 0x18);
            if mode.is_null() {
                return false;
            }
            if field::<u8>(mode, 0x415) & 1 == 0 {
                return true;
            }
            let states = ((base + s.ped_states) as *const *const u8).read();
            !states.is_null() && states.add(index).read() & 3 != 2
        }
    }

    // SAFETY: live ped in this pass. Grouped animations may wait for a
    // partner, and combatants can interact with the player outside the view.
    unsafe fn idle_solo_ped(&self, id: u32, checked_views: bool) -> Result<(), Protection> {
        let index = ped_index(id).ok_or(Protection::Missing)?;
        if self.groups.is_null() {
            return Err(Protection::Missing);
        }
        unsafe {
            let group = (self.lookup)(self.groups.add(0x280), id);
            if !group.is_null() && field::<u32>(group, 4) > 1 {
                return Err(Protection::Group);
            }
            let data = (self.ped)(id);
            if data.is_null() {
                return (checked_views && self.empty_ped_slots(index))
                    .then_some(())
                    .ok_or(Protection::Missing);
            }
            let mind = field::<*const u8>(data, 0x1078);
            if mind.is_null() {
                return Err(Protection::Missing);
            }
            if field::<u32>(mind, 0x180).wrapping_sub(self.clock) as i32 > 0 {
                return Err(Protection::Deadline);
            }
            if field::<u32>(mind, 0x1a0) != 0 || field::<u32>(mind, 0x1ac) != 0 {
                return Err(Protection::Combat);
            }
            Ok(())
        }
    }

    // SAFETY: each item refers to a live entity while the list is sorted
    // and scheduled. The caller has exclusive access to this tick's list.
    unsafe fn adjust(
        &self,
        bands: &Bands,
        items: &mut [Item],
        views: Option<&view::Pair>,
        record: &mut impl FnMut(Event),
    ) -> usize {
        let mut changed = 0;
        for item in items {
            let entity = item.entity;
            if !observed(item.visibility)
                || entity.is_null()
                || entity == self.player
                || self.targets.contains(&entity)
            {
                continue;
            }
            let Some((score, period)) = bands.slower(item.score, self.step) else {
                continue;
            };
            unsafe {
                let kind = field::<u8>(entity, 0x30);
                let radius = match kind {
                    VEHICLE => 80.0,
                    PED => 48.0,
                    _ => continue,
                };
                let position = field::<Position>(entity, 0x70);
                if !position.far_from(self.origin, radius) {
                    continue;
                }
                record(Event::Distant(item.visibility));
                // Only pedestrians on the observed list can use the second
                // check. Never interpret a nonzero flag as proof of visibility
                // or invisibility. Leave all higher bits and vehicles alone.
                let offscreen = match (kind, views) {
                    (PED, Some(pair)) => pair.outside(position),
                    _ => item.visibility == 0,
                };
                if !offscreen {
                    continue;
                }
                record(Event::Outside);
                if kind == PED
                    && let Err(reason) = self.idle_solo_ped(field(entity, 0x9c), views.is_some())
                {
                    record(Event::Protected(reason));
                    continue;
                }
            }
            item.score = score;
            // SAFETY: the live entity is still part of this assignment.
            record(Event::Adjusted {
                id: unsafe { field(entity, 0x9c) },
                period,
            });
            changed += 1;
        }
        changed
    }
}

pub(super) unsafe extern "system" fn assign(manager: *mut u8, list: *mut List) {
    let rt = RUNTIME.get().expect("installed before title execution");
    // SAFETY: the title owns the arguments until the call returns.
    unsafe { assign_in(rt, manager, list, jaxe_hle::mousehook::pause_for_cap()) };
}

pub(super) unsafe fn assign_in(rt: &Runtime, manager: *mut u8, list: *mut List, paused: bool) {
    unsafe {
        assign_with_views(
            rt,
            manager,
            list,
            paused,
            jaxe_gpu::dlssfg::try_presented_views,
        )
    }
}

pub(super) type Views = [(jaxe_gpu::dlssfg::Camera, std::time::Instant); 2];

pub(super) unsafe fn assign_with_views(
    rt: &Runtime,
    manager: *mut u8,
    list: *mut List,
    paused: bool,
    views: impl FnOnce() -> Option<Views>,
) {
    // SAFETY: original call signature and lifetime checked by the installer.
    let native: unsafe extern "system" fn(*mut u8, *mut List) =
        unsafe { std::mem::transmute(rt.base + rt.sites.assign) };
    #[cfg(feature = "bench")]
    let timer = super::profile::assignment();
    #[cfg(feature = "bench")]
    let mut observation = probe::Pass::begin();
    if !paused {
        #[cfg(feature = "bench")]
        let record = |event| {
            if let Some(pass) = &mut observation {
                pass.record(event);
            }
        };
        #[cfg(not(feature = "bench"))]
        let record = |_| {};
        // SAFETY: both arguments are provided by the original caller.
        let changed = unsafe { prepare(rt, manager, list, views, record) };
        if changed != 0 {
            static FIRST: Once = Once::new();
            FIRST.call_once(|| {
                tracing::info!(
                    changed,
                    "fast simulation: first background priorities adjusted"
                )
            });
        }
    }
    // SAFETY: the original pass always runs, including on every fallback.
    #[cfg(feature = "bench")]
    let timer = timer.map(|t| t.prepared());
    unsafe { native(manager, list) };
    #[cfg(feature = "bench")]
    if let Some(t) = timer {
        t.assigned();
    }
    #[cfg(feature = "bench")]
    if let Some(pass) = observation {
        // SAFETY: the original pass sorts but does not release the entities.
        // Its caller traverses the same list immediately afterwards.
        unsafe { pass.finish(rt) };
    }
}

unsafe fn prepare(
    rt: &Runtime,
    manager: *const u8,
    list: *mut List,
    views: impl FnOnce() -> Option<Views>,
    mut record: impl FnMut(Event),
) -> usize {
    // SAFETY: assignment has exclusive access until the native pass begins.
    unsafe {
        let list = &*list;
        if list.items.is_null()
            || list.count == 0
            || list.count > list.capacity
            || list.count > 131_072
        {
            return 0;
        }
        let Some(bands) = Bands::read(manager) else {
            return 0;
        };
        let step = ((rt.base + rt.sites.real_step) as *const f32).read();
        if !(0.001..=1.0 / 30.0).contains(&step) {
            return 0;
        }
        let limit = bands.eligible_below(step);
        if limit <= 0.0 {
            return 0;
        }
        let items = std::slice::from_raw_parts_mut(list.items, list.count as usize);
        record(Event::Inspected(items.len()));
        let views = views();
        // Skip an ineligible prefix without resolving the player, targets,
        // groups or any entity. Check flagged entries only with camera data.
        let Some(first) = items.iter().position(|item| {
            (item.visibility == 0 || (views.is_some() && observed(item.visibility)))
                && item.score > 0.0
                && item.score < limit
                && !item.entity.is_null()
        }) else {
            return 0;
        };
        let Some(world) = World::current(rt, step) else {
            return 0;
        };
        let pair = views.and_then(|v| view::Pair::new(v, Instant::now(), world.origin));
        record(Event::Camera(pair.is_some()));
        world.adjust(&bands, &mut items[first..], pair.as_ref(), &mut record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ped_index_checks_kind_and_sentinel_but_allows_generation_bits() {
        assert_eq!(ped_index(0x60000), Some(0));
        assert_eq!(ped_index(0xf007fffe), Some(0x1fffe));
        assert_eq!(ped_index(0x7ffff), None);
        assert_eq!(ped_index(0x40003), None);
    }

    #[test]
    fn prefilter_matches_the_slow_band_decision_including_exact_cutoffs() {
        for count in 2..=4 {
            let bands = Bands {
                thresholds: [16900., 90000., 302500.],
                periods: [1, 2, 3, 6],
                count,
            };
            for step in [0.001, 1. / 60., 1. / 45., 1. / 40., 1. / 30.] {
                for score in [
                    f32::NAN,
                    -1.,
                    0.,
                    1.,
                    16899.,
                    16900.,
                    89999.,
                    90000.,
                    302500.,
                    f32::INFINITY,
                ] {
                    assert_eq!(
                        score > 0. && score < bands.eligible_below(step),
                        bands.slower(score, step).is_some()
                    );
                }
            }
        }
    }

    #[test]
    fn no_new_periods_or_guesses_when_native_bands_are_missing_or_invalid() {
        let mut manager = [0u8; 0x150];
        let read = |memory: &[u8; 0x150]| {
            // SAFETY: all active fields fit in the initialized fixture.
            unsafe { Bands::read(memory.as_ptr()) }
        };
        for count in [0, 1, 5] {
            manager[0xf4] = count;
            assert!(read(&manager).is_none());
        }
        manager[0xf4] = 2;
        manager[0x140..0x142].copy_from_slice(&[1, 2]);
        for cutoff in [0.0f32, -1.0, f32::NAN, f32::INFINITY] {
            manager[0x124..0x128].copy_from_slice(&cutoff.to_ne_bytes());
            assert!(read(&manager).is_none());
        }
        manager[0x124..0x128].copy_from_slice(&16f32.to_ne_bytes());
        manager[0x141] = 1;
        assert!(read(&manager).is_none());
        manager[0x141] = 5;
        assert_eq!(read(&manager).unwrap().slower(1.0, 0.01), None);
        manager[0x141] = 2;
        let bands = read(&manager).unwrap();
        for score in [0.0, -1.0, 16.0, f32::NAN] {
            assert_eq!(bands.slower(score, 0.01), None);
        }
        assert_eq!(bands.slower(15.0, 0.01), Some((16.0, 2)));
    }
}
