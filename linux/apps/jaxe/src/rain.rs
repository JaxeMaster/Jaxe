//! Brings back missing rain in free roam: the title often blends in a wet weather type whose own
//! preset carries no rain, so the sky is grey and nothing falls.
//!
//! Ported from `skuza-oss/vodka` (commits e8e1a6c2, 2ee84de3, bc03b222,
//! GPL-3.0-or-later), adapted from @kGierek's rebase (#2326, originally #1652) of Enlil's
//! rain fix (GPL-3.0-or-later), based on KetcappDev's Larp Universal Rain Fix
//! (MIT, <https://github.com/KetcappDev/Larp-Universal-Rain-Fix>).
//! Rain/sky mismatch reported in skuza-oss/vodka#3258. The atmosphere field
//! and precipitation tags follow the findings in #4407 and VODKA v0.9.0.
//!
//! The title's weather step (+0xB0_C990) calls its dynamic update once a frame and then computes
//! everything from the types it picked. The hook runs between the two, on whichever title thread
//! has the step, and reads both types again each time: a save load can rebuild their table in place.

use std::mem::offset_of;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use jaxe_game::hooks::Rain;
use jaxe_linux::title::{Bits, read};
use jaxe_loader::detour::{DetourError, detour};
use jaxe_loader::title_read;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static AVAILABLE: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(true);
static TITLE: Mutex<Option<(Title, State)>> = Mutex::new(None);

pub fn available() -> bool {
    AVAILABLE.load(Ordering::Relaxed)
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

extern "win64" fn update() {
    // SAFETY: detour publishes the original, which takes and returns nothing, before it
    // redirects the entry.
    let original = unsafe {
        std::mem::transmute::<usize, extern "win64" fn()>(ORIGINAL.load(Ordering::Acquire))
    };
    original();
    if let Some((title, state)) = &mut *TITLE.lock().unwrap_or_else(PoisonError::into_inner) {
        state.tick(title, enabled());
    }
}

/// # Safety
/// The retail image at `base` has passed the hook table checks and no title thread is running.
pub unsafe fn place(base: usize, globals: Rain) -> Result<(), DetourError> {
    let hook = globals.update;
    *TITLE.lock().unwrap_or_else(PoisonError::into_inner) =
        Some((Title { base, globals }, State::default()));
    // SAFETY: the checked prologue consists of whole instructions and `update` has the title
    // function's signature.
    unsafe {
        detour(
            base + hook.rva,
            hook.entry,
            hook.rip_relative,
            update as *const () as usize,
            &ORIGINAL,
        )?;
    }
    AVAILABLE.store(true, Ordering::Relaxed);
    Ok(())
}

/// The cycle's types start here; below are the base types, known by their own names.
const FIRST_CYCLE_TYPE: usize = 17;
const MAX_TYPES: usize = 512;
const RAINY_BASE_TYPES: [usize; 5] = [7, 8, 10, 11, 12];
/// The two sunny atmospheres that hide an otherwise wet sky.
const CLEAR_SKIES: [u32; 2] = [0x85F8_C434, 0x11B4_94D3];
/// Where a weather preset holds how hard it rains.
const PRESET_RAIN: usize = 0x18;

/// The base type that rains for a wet kind (its name hash), if it is one.
fn rainy_base(kind: u32) -> Option<usize> {
    Some(match kind {
        0x54A6_9840 => 8,  // rain -> rain
        0x7D71_0BF6 => 10, // heavyrain -> thunderstorm
        0xE726_79D5 => 12, // shower -> shower
        0x031E_5073 => 12, // showers -> shower
        0xE7CB_5783 => 10, // heavyshower -> thunderstorm
        0x995C_7F44 => 7,  // drizzle -> drizzle
        0x7C1C_4A13 => 10, // thunderstorm -> thunderstorm
        0x6515_D1FA => 11, // tropicalstorm -> hurricane
        0x320D_0951 => 11, // hurricane -> hurricane
        0xB677_829F => 8,  // thunder -> rain (the title's own thunder is dry)
        0x606D_FA69 => 10, // thunderlightning -> thunderstorm
        _ => return None,
    })
}

/// The least rain for a precipitation modifier, the hash of
/// w_mod_precip_{20,40,60,80,100}_{drizzle,rain,heavyrain}: a shower can carry a much stronger
/// one, which its sound follows, than the base type it falls back to.
fn precipitation_floor(modifier: u32) -> Option<f32> {
    match modifier {
        0xCCF4_59BC | 0x2F81_3006 | 0xF959_E7D1 => Some(0.2),
        0x342D_C4B6 | 0xDAB7_C79C | 0xE45B_8E26 => Some(0.4),
        0x2C20_7B4E | 0x7534_96AE | 0xF10E_1333 => Some(0.6),
        0xCE5F_F86F | 0x341E_67D4 | 0x2574_1297 => Some(0.8),
        0x2ADD_2736 | 0x2045_4440 | 0x60CE_51BB => Some(1.0),
        _ => None,
    }
}

/// How hard the preset at `preset` rains; a type without one stays dry.
fn rain(preset: usize) -> Option<f32> {
    if preset == 0 {
        return Some(0.0);
    }
    let amount = read::<f32>(preset.checked_add(PRESET_RAIN)?)?;
    amount.is_finite().then_some(amount.max(0.0))
}

/// Replaces `old` in a title record, unless the title has put something else there. The value goes
/// in with one store: other title threads read the records.
fn swap<T: Bits + PartialEq>(at: usize, old: T, new: T) -> bool {
    read::<T>(at) == Some(old) && title_read::write(at, new.as_bytes())
}

/// A weather type, as the title's loader (+0x236_F3F0) fills it in.
#[derive(Clone, Copy)]
#[repr(C)]
struct Type {
    name: u32,
    atmosphere: u32,
    modifiers: [u32; 7],
    _unused: u32,
    preset: usize,
    /// Its kind, which starts with the hash of the kind's name.
    kind: usize,
}

// SAFETY: integers with no padding between them.
unsafe impl Bits for Type {}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Blend {
    prev: i32,
    /// -1: `prev` alone.
    next: i32,
    interp: f32,
}

/// What a wet type's record held, and what it holds while its rain is brought back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Patch {
    index: usize,
    kind: u32,
    original: usize,
    replacement: usize,
    clear_sky: Option<u32>,
}

type Patches = [Option<Patch>; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Types {
    table: usize,
    count: usize,
}

impl Types {
    /// None while the table is not there, or too short to hold a type of the cycle.
    fn new(table: usize, count: u32) -> Option<Self> {
        let count = count as usize;
        (table != 0 && count > FIRST_CYCLE_TYPE && count <= MAX_TYPES)
            .then_some(Self { table, count })
    }

    fn record(&self, index: usize) -> Option<(usize, Type)> {
        if index >= self.count {
            return None;
        }
        let at = self.table.checked_add(index * size_of::<Type>())?;
        Some((at, read(at)?))
    }

    /// The hash of the kind of weather a type is.
    fn kind(index: usize, record: &Type) -> Option<u32> {
        match record.kind {
            0 if index < FIRST_CYCLE_TYPE => Some(record.name),
            0 => Some(0),
            named => read(named),
        }
    }

    /// How hard the type rains and the change its record needs for that. None: something it takes
    /// is missing, as in a table still being filled; the next frame tries again.
    fn sample(&self, index: usize, old: &Patches) -> Option<(f32, Option<Patch>)> {
        let (_, record) = self.record(index)?;
        let kind = Self::kind(index, &record)?;
        let Some(base) = rainy_base(kind) else {
            return Some((rain(record.preset)?, None));
        };
        let ours = old.iter().flatten().find(|p| {
            p.index == index
                && p.kind == kind
                && [p.original, p.replacement].contains(&record.preset)
        });
        let original = ours.map_or(record.preset, |p| p.original);
        let own_rain = rain(original)?;
        let (_, base) = self.record(base)?;
        let (replacement, mut amount) = if own_rain > 0.0 {
            (original, own_rain)
        } else {
            (base.preset, rain(base.preset)?)
        };
        if amount <= 0.0 {
            return None;
        }
        let mut clear_sky = None;
        if index >= FIRST_CYCLE_TYPE {
            if let Some(floor) = record
                .modifiers
                .iter()
                .find_map(|&m| precipitation_floor(m))
            {
                amount = amount.max(floor);
            }
            // Every other atmosphere, a custom weather's included, stays.
            clear_sky = match record.atmosphere {
                0 => ours.and_then(|p| p.clear_sky),
                sky => (CLEAR_SKIES.contains(&sky) && base.atmosphere == 0).then_some(sky),
            };
        }
        let changed = original != replacement || clear_sky.is_some();
        Some((
            amount,
            changed.then_some(Patch {
                index,
                kind,
                original,
                replacement,
                clear_sky,
            }),
        ))
    }

    /// Both changes and the blended rain, worked out before either is written.
    fn plan(&self, blend: Blend, old: &Patches) -> Option<(Patches, f32)> {
        let (prev, a) = self.sample(usize::try_from(blend.prev).ok()?, old)?;
        let (next, b) = if blend.next == -1 || blend.next == blend.prev {
            (prev, None)
        } else {
            self.sample(usize::try_from(blend.next).ok()?, old)?
        };
        let interp = if blend.interp.is_finite() {
            blend.interp.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let amount = prev + (next - prev) * interp;
        if amount <= 0.0 {
            return None;
        }
        let patches = [a, b];
        if patches != *old && patches != [None; 2] {
            for base in RAINY_BASE_TYPES {
                if rain(self.record(base)?.1.preset)? <= 0.0 {
                    return None;
                }
            }
        }
        Some((patches, amount.min(1.0)))
    }

    /// Puts back what `patch` changed. A save load can rebuild the table in place, so another
    /// kind, a preset the title has set since or one that is gone is left alone.
    fn restore(&self, patch: &Patch) {
        let Some((at, record)) = self.record(patch.index) else {
            return;
        };
        if Self::kind(patch.index, &record) != Some(patch.kind)
            || ![patch.original, patch.replacement].contains(&record.preset)
        {
            return;
        }
        if rain(patch.original).is_some() {
            swap(
                at + offset_of!(Type, preset),
                patch.replacement,
                patch.original,
            );
        }
        if let Some(clear) = patch.clear_sky {
            swap(at + offset_of!(Type, atmosphere), 0, clear);
        }
    }
}

struct Title {
    base: usize,
    globals: Rain,
}

impl Title {
    /// One of the globals the hook table names: the image's data stays mapped.
    fn global<T: Bits>(&self, rva: usize) -> T {
        // SAFETY: an aligned field of the mapped image, and any bits are a `T`.
        unsafe { ((self.base + rva) as *const T).read_volatile() }
    }

    /// Whether a mission or a cutscene brings its own weather. A weather the player or a mod
    /// holds in free roam does not count.
    fn owns_weather(&self) -> bool {
        let manager: usize = self.global(self.globals.atmospheres);
        self.global::<u8>(self.globals.mission) != 0
            || manager != 0 && manager.checked_add(4).and_then(read::<u32>) != Some(0)
    }

    fn blend(&self) -> Blend {
        let g = &self.globals;
        let held = [g.overridden, g.forced].map(|rva| self.global::<i32>(rva));
        if let Some(prev) = held.into_iter().find(|&index| index >= 0) {
            return Blend {
                prev,
                next: -1,
                interp: 0.0,
            };
        }
        Blend {
            prev: self.global(g.blend),
            next: self.global(g.blend + 4),
            interp: self.global(g.blend + 8),
        }
    }

    fn types(&self) -> Option<Types> {
        Types::new(
            self.global(self.globals.types),
            self.global(self.globals.type_count),
        )
    }
}

#[derive(Default)]
struct State {
    table: usize,
    patches: Patches,
    /// The rain override's bits as the title had them, and as last written here.
    fx: Option<(u32, u32)>,
    logged: Option<(i32, i32, usize)>,
}

impl State {
    fn tick(&mut self, title: &Title, enabled: bool) {
        if !enabled && self.fx.is_none() && self.patches == [None; 2] {
            return;
        }
        let owned = title.owns_weather();
        let blend = (enabled && !owned).then(|| title.blend());
        // SAFETY: an aligned word of the image's data, which stays mapped and writable; the title
        // reads and writes it as a whole.
        let fx =
            unsafe { AtomicU32::from_ptr((title.base + title.globals.rain_override) as *mut u32) };
        self.update(title.types(), blend, fx);

        let changed = self.patches.iter().flatten().count();
        let driven = self.fx.zip(blend).map(|(_, b)| (b.prev, b.next, changed));
        if driven == self.logged {
            return;
        }
        self.logged = driven;
        match (driven, self.fx) {
            (Some((prev, next, changed)), Some((_, intensity))) => {
                let intensity = f32::from_bits(intensity);
                tracing::info!(
                    prev,
                    next,
                    changed,
                    intensity,
                    "rain fix: driving falling rain"
                );
            }
            _ => {
                let reason = match (enabled, owned) {
                    (false, _) => "disabled",
                    (_, true) => "mission or cutscene",
                    _ => "dry or external",
                };
                tracing::info!(reason, "rain fix: released");
            }
        }
    }

    fn release_fx(&mut self, fx: &AtomicU32) {
        if let Some((original, mine)) = self.fx.take() {
            let _ = fx.compare_exchange(mine, original, Ordering::Relaxed, Ordering::Relaxed);
        }
    }

    fn update(&mut self, types: Option<Types>, blend: Option<Blend>, fx: &AtomicU32) {
        let Some(types) = types else {
            // The changes stay remembered: the same table may come back.
            self.release_fx(fx);
            return;
        };
        if self.table != types.table {
            self.release_fx(fx);
            self.patches = [None; 2];
            self.table = types.table;
        }
        // A count that is short for a moment hides a changed record: remember it until the record
        // is back, and hold nothing else meanwhile.
        let hidden = self.patches.map(|p| p.filter(|p| p.index >= types.count));
        if hidden != [None; 2] {
            self.release_presets(&types);
            self.patches = hidden;
            self.release_fx(fx);
            return;
        }

        let plan = blend.and_then(|b| types.plan(b, &self.patches));
        let (wanted, amount) = plan.map_or(([None; 2], None), |(p, amount)| (p, Some(amount)));
        for old in self
            .patches
            .iter()
            .filter(|p| !wanted.contains(p))
            .flatten()
        {
            types.restore(old);
        }
        for patch in wanted.iter().flatten() {
            let Some((at, record)) = types.record(patch.index) else {
                continue;
            };
            let held = self.patches.contains(&Some(*patch)) && record.preset == patch.replacement;
            if !held
                && !swap(
                    at + offset_of!(Type, preset),
                    patch.original,
                    patch.replacement,
                )
            {
                // Another writer was faster, or the page is not writable: hold nothing.
                wanted.iter().flatten().for_each(|p| types.restore(p));
                self.release_presets(&types);
                self.patches = [None; 2];
                self.release_fx(fx);
                return;
            }
        }
        // The skies follow once both presets are in, and again when the title sets them back.
        for patch in wanted.iter().flatten() {
            if let Some((at, _)) = types.record(patch.index)
                && let Some(clear) = patch.clear_sky
            {
                swap(at + offset_of!(Type, atmosphere), clear, 0);
            }
        }
        self.patches = wanted;

        let Some(amount) = amount else {
            self.release_fx(fx);
            return;
        };
        let now = fx.load(Ordering::Relaxed);
        let original = match self.fx {
            Some((original, mine)) if mine == now => original,
            // Negative: the title takes the rain from the weather around the camera. Anything else
            // is a value of its own, which stands.
            _ if (f32::MIN..0.0).contains(&f32::from_bits(now)) => now,
            _ => {
                self.fx = None;
                return;
            }
        };
        let mine = amount.to_bits();
        self.fx = fx
            .compare_exchange(now, mine, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
            .then_some((original, mine));
    }

    fn release_presets(&self, types: &Types) {
        self.patches.iter().flatten().for_each(|p| types.restore(p));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use jaxe_game::RETAIL_BLAKE3;
    use jaxe_game::hooks::{HookError, Image, for_build};
    use jaxe_linux::mem::{Access, Mapping};

    const WET: Blend = Blend {
        prev: 17,
        next: -1,
        interp: 1.0,
    };
    const DRY: Blend = Blend {
        prev: 0,
        next: -1,
        interp: 0.0,
    };

    /// The title's weather table in small: the base types that rain, and two types of the cycle
    /// that are wet by kind and dry by preset.
    struct World {
        records: [AtomicUsize; 19 * size_of::<Type>() / 8],
        wet: [AtomicU32; 7],
        dry: [AtomicU32; 7],
        kind: AtomicU32,
        fx: AtomicU32,
    }

    impl World {
        fn new() -> Self {
            Self {
                records: std::array::from_fn(|_| AtomicUsize::new(0)),
                wet: std::array::from_fn(|_| AtomicU32::new(0.75f32.to_bits())),
                dry: std::array::from_fn(|_| AtomicU32::new(0)),
                kind: AtomicU32::new(0x54A6_9840),
                fx: AtomicU32::new((-1.0f32).to_bits()),
            }
        }

        /// Fills the table in, as the title does again on a load.
        fn init(&self) -> Types {
            for i in RAINY_BASE_TYPES {
                self.put(i, self.wet());
            }
            for i in [17, 18] {
                self.records[(i * size_of::<Type>() + offset_of!(Type, kind)) / 8]
                    .store(self.kind.as_ptr() as usize, Ordering::Relaxed);
                self.put(i, self.dry());
            }
            Types::new(self.records.as_ptr() as usize, 19).unwrap()
        }

        fn slot(&self, index: usize) -> &AtomicUsize {
            &self.records[(index * size_of::<Type>() + offset_of!(Type, preset)) / 8]
        }

        fn put(&self, index: usize, preset: usize) {
            self.slot(index).store(preset, Ordering::Relaxed);
        }

        fn preset(&self, index: usize) -> usize {
            self.slot(index).load(Ordering::Relaxed)
        }

        fn wet(&self) -> usize {
            self.wet.as_ptr() as usize
        }

        fn dry(&self) -> usize {
            self.dry.as_ptr() as usize
        }

        /// The word at `offset` of type 17's record: its atmosphere or a modifier.
        fn word(&self, offset: usize) -> &AtomicU32 {
            let at = self.records.as_ptr() as usize + 17 * size_of::<Type>() + offset;
            // SAFETY: an aligned half of one of the records' words.
            unsafe { AtomicU32::from_ptr(at as *mut u32) }
        }

        fn sky(&self) -> &AtomicU32 {
            self.word(offset_of!(Type, atmosphere))
        }

        fn intensity(&self) -> f32 {
            f32::from_bits(self.fx.load(Ordering::Relaxed))
        }
    }

    #[test]
    fn a_missing_next_type_and_an_interp_out_of_range_preserve_rain() {
        let world = World::new();
        let types = world.init();
        let rain =
            |prev, next, interp| Some(types.plan(Blend { prev, next, interp }, &[None; 2])?.1);
        assert_eq!(rain(17, -1, 0.5), Some(0.75));
        assert_eq!(rain(17, 17, 0.5), Some(0.75));
        assert_eq!(rain(17, 0, 0.5), Some(0.375));
        assert_eq!(rain(17, 0, -0.2), Some(0.75));
        assert_eq!(rain(17, 0, f32::NAN), Some(0.75));
        assert_eq!(rain(0, 17, 1.5), Some(0.75));
    }

    #[test]
    fn every_wet_kind_has_a_rainy_base_type() {
        for kind in [
            0x54A6_9840,
            0x7D71_0BF6,
            0xE726_79D5,
            0x031E_5073,
            0xE7CB_5783,
            0x995C_7F44,
            0x7C1C_4A13,
            0x6515_D1FA,
            0x320D_0951,
            0xB677_829F,
            0x606D_FA69,
        ] {
            assert!(
                rainy_base(kind).is_some_and(|base| RAINY_BASE_TYPES.contains(&base)),
                "{kind:#x}"
            );
        }
        assert_eq!(rainy_base(0x614A_1F91), None, "sunny");
    }

    #[test]
    fn a_table_of_another_size_and_addresses_with_nothing_there_are_refused() {
        let world = World::new();
        let types = world.init();
        for (table, count) in [(0, 19), (types.table, 17), (types.table, 513)] {
            assert_eq!(Types::new(table, count), None, "{table:#x} {count}");
        }
        for index in [19, usize::MAX] {
            assert!(types.record(index).is_none());
        }
        for table in [8, usize::MAX - 7] {
            let gone = Types { table, count: 19 };
            assert!(gone.plan(WET, &[None; 2]).is_none(), "{table:#x}");
            assert_eq!(rain(table), None, "{table:#x}");
        }
    }

    #[test]
    fn a_table_that_cannot_be_written_is_left_as_it_is() {
        let world = World::new();
        world.init();
        let records = world
            .records
            .each_ref()
            .map(|word| word.load(Ordering::Relaxed));
        let len = size_of_val(&records);
        let mut page = Mapping::anonymous(len, Access::ReadWrite).unwrap();
        page.as_mut_slice().unwrap()[..len].copy_from_slice(records.as_bytes());
        page.protect(0..len, Access::Read).unwrap();
        let mut state = State::default();
        state.update(Types::new(page.addr(), 19), Some(WET), &world.fx);
        assert_eq!(state.patches, [None; 2]);
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn wet_blend_releases_both_presets_and_fx_on_dry_or_disable() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        for stop in [Some(DRY), None] {
            let half = Blend {
                next: 0,
                interp: 0.5,
                ..WET
            };
            state.update(Some(types), Some(half), &world.fx);
            assert_eq!(world.intensity(), 0.375);
            assert_eq!(world.preset(17), world.wet());
            assert_eq!(world.preset(18), world.dry());
            state.update(Some(types), Some(Blend { next: 18, ..WET }), &world.fx);
            assert_eq!(world.preset(18), world.wet());
            assert_eq!(world.intensity(), 0.75);
            state.update(Some(types), stop, &world.fx);
            assert_eq!([17, 18].map(|i| world.preset(i)), [world.dry(); 2]);
            assert_eq!(world.intensity(), -1.0);
        }
    }

    #[test]
    fn load_rechecks_rebuilt_records_and_never_restores_into_another_table() {
        let a = World::new();
        let b = World::new();
        let mut state = State::default();
        let first = a.init();
        state.update(Some(first), Some(WET), &a.fx);
        a.init();
        state.update(Some(first), Some(WET), &a.fx);
        assert_eq!(a.preset(17), a.wet());
        let second = b.init();
        state.update(Some(second), Some(WET), &a.fx);
        assert_eq!(b.preset(17), b.wet());
        state.update(Some(second), None, &a.fx);
        assert_eq!(b.preset(17), b.dry());
        assert_eq!(a.preset(17), a.wet());
        assert_eq!(a.intensity(), -1.0);
    }

    #[test]
    fn transient_unavailable_table_preserves_patches_until_restore() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        state.update(Some(types), Some(WET), &world.fx);
        state.update(None, Some(WET), &world.fx);
        assert_eq!(world.preset(17), world.wet());
        assert_eq!(world.intensity(), -1.0);
        // The same table returns while the fix is off.
        state.update(Some(types), None, &world.fx);
        assert_eq!(world.preset(17), world.dry());
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn title_owned_values_survive_release_and_wet_updates() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        for own in [0.25f32, f32::INFINITY, f32::NAN] {
            world.fx.store(own.to_bits(), Ordering::Relaxed);
            for blend in [Some(WET), None] {
                state.update(Some(types), blend, &world.fx);
                assert_eq!(world.fx.load(Ordering::Relaxed), own.to_bits());
            }
        }

        // Once the title clears its override the fix drives it, and yields to the next one.
        world.fx.store((-1.0f32).to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.intensity(), 0.75);
        world.put(17, 0);
        world.fx.store(0.1f32.to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.preset(17), world.wet());
        assert_eq!(world.intensity(), 0.1);
        state.update(Some(types), None, &world.fx);
        assert_eq!(world.preset(17), 0);
        assert_eq!(world.intensity(), 0.1);
        world.fx.store((-1.0f32).to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.intensity(), 0.75);
        state.update(Some(types), None, &world.fx);
        assert_eq!(world.intensity(), -1.0);
        assert_eq!(world.preset(17), 0);
    }

    #[test]
    fn invalid_or_partial_weather_never_leaves_a_partial_patch() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        for index in [12, 18] {
            world.put(index, usize::MAX - 3);
            state.update(Some(types), Some(Blend { next: 18, ..WET }), &world.fx);
            assert_eq!(world.preset(17), world.dry());
            assert_eq!(world.intensity(), -1.0);
            world.init();
        }
        state.update(Some(types), Some(WET), &world.fx);
        state.update(Some(types), Some(Blend { next: 19, ..WET }), &world.fx);
        assert_eq!(world.intensity(), -1.0);
        assert_eq!(world.preset(17), world.dry());
        world.wet[6].store(f32::NAN.to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn wet_seasonal_type_releases_clear_sky_and_restores_it_with_the_preset() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        for clear in CLEAR_SKIES {
            world.sky().store(clear, Ordering::Relaxed);
            state.update(Some(types), Some(WET), &world.fx);
            assert_eq!(world.preset(17), world.wet());
            assert_eq!(world.sky().load(Ordering::Relaxed), 0);
            // Some loads put back the preset alone.
            world.put(17, world.dry());
            state.update(Some(types), Some(WET), &world.fx);
            assert_eq!(world.preset(17), world.wet());
            state.update(Some(types), None, &world.fx);
            assert_eq!(world.preset(17), world.dry());
            assert_eq!(world.sky().load(Ordering::Relaxed), clear);
        }
        state.update(Some(types), Some(WET), &world.fx);
        world.sky().store(123, Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        state.update(Some(types), Some(DRY), &world.fx);
        assert_eq!(world.sky().load(Ordering::Relaxed), 123);
        assert_eq!(world.preset(17), world.dry());
    }

    #[test]
    fn wet_title_preset_stays_and_a_new_one_keeps_its_own_sky() {
        let world = World::new();
        let types = world.init();
        let clear = CLEAR_SKIES[1];
        world.put(17, world.wet());
        world.sky().store(clear, Ordering::Relaxed);
        let mut state = State::default();
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.sky().load(Ordering::Relaxed), 0);
        assert_eq!(world.preset(17), world.wet());
        state.update(Some(types), None, &world.fx);
        assert_eq!(world.sky().load(Ordering::Relaxed), clear);
        state.update(Some(types), Some(WET), &world.fx);
        world.put(17, world.dry());
        state.update(Some(types), None, &world.fx);
        assert_eq!(world.sky().load(Ordering::Relaxed), 0);
        assert_eq!(world.preset(17), world.dry());
    }

    #[test]
    fn shower_strength_follows_precipitation_and_blends_with_dry_weather() {
        let world = World::new();
        let types = world.init();
        world.kind.store(0xE726_79D5, Ordering::Relaxed);
        world.wet[6].store(0.2f32.to_bits(), Ordering::Relaxed);
        let mut state = State::default();
        let half = Blend {
            prev: 0,
            next: 17,
            interp: 0.5,
        };
        state.update(Some(types), Some(half), &world.fx);
        assert_eq!(world.intensity(), 0.1);
        world
            .word(offset_of!(Type, modifiers))
            .store(0x2045_4440, Ordering::Relaxed); // full rain
        state.update(Some(types), Some(half), &world.fx);
        assert_eq!(world.intensity(), 0.5);
        state.update(Some(types), Some(DRY), &world.fx);
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn working_rain_is_left_in_place_and_particle_intensity_is_capped() {
        let world = World::new();
        let types = world.init();
        world.wet[6].store(1.5f32.to_bits(), Ordering::Relaxed);
        let mut state = State::default();
        state.update(Some(types), Some(Blend { prev: 8, ..WET }), &world.fx);
        assert_eq!(state.patches, [None; 2]);
        assert_eq!(world.intensity(), 1.0);
        state.update(Some(types), Some(DRY), &world.fx);
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn shrink_and_blend_change_with_two_owned_patches_restores_in_bounds_slot() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        state.update(Some(types), Some(Blend { next: 18, ..WET }), &world.fx);
        assert_eq!([17, 18].map(|i| world.preset(i)), [world.wet(); 2]);
        // The count hides type 18 just as the blend lets go of it.
        let shrunk = Types { count: 18, ..types };
        state.update(Some(shrunk), Some(WET), &world.fx);
        assert_eq!(
            [17, 18].map(|i| world.preset(i)),
            [world.dry(), world.wet()]
        );
        assert_eq!(world.intensity(), -1.0);
        state.update(Some(types), Some(DRY), &world.fx);
        assert_eq!([17, 18].map(|i| world.preset(i)), [world.dry(); 2]);
    }

    struct Bytes(Vec<(usize, Vec<u8>)>);

    impl Image for Bytes {
        fn bytes_at(&self, rva: usize, len: usize) -> Option<&[u8]> {
            let found = self
                .0
                .iter()
                .find(|(at, bytes)| (*at, bytes.len()) == (rva, len));
            found.map(|(_, bytes)| &bytes[..])
        }
    }

    /// The title's image with nothing in it but what the fix reads, at the real table's places.
    pub(crate) struct FakeTitle {
        title: Title,
        world: Box<World>,
        _image: Mapping,
    }

    impl FakeTitle {
        fn new() -> Self {
            // The bytes the real table expects, which an empty image's refusal names.
            let Err(HookError::Mismatch(all)) = for_build(RETAIL_BLAKE3, &Bytes(Vec::new())) else {
                panic!("an empty image was accepted")
            };
            let retail = Bytes(all.into_iter().map(|m| (m.rva, m.expected)).collect());
            let globals = for_build(RETAIL_BLAKE3, &retail).unwrap().rain.unwrap();
            let image =
                Mapping::anonymous(globals.overridden + 4, Access::ReadWriteExecute).unwrap();
            let base = image.addr();
            let fake = Self {
                title: Title { base, globals },
                world: Box::new(World::new()),
                _image: image,
            };
            fake.put(globals.types, fake.world.init().table);
            fake.put(globals.type_count, 19u32);
            fake.put(globals.blend, [0i32, -1, 0]);
            fake.put(globals.forced, -1i32);
            fake.put(globals.overridden, -1i32);
            fake.put(globals.rain_override, -1.0f32);
            fake
        }

        /// The same, whose update picks the wet type 17, with the hook on it.
        pub(crate) fn placed() -> Self {
            let fake = Self::new();
            let globals = fake.title.globals;
            let mut code = globals.update.entry.to_vec(); // push rsi; sub rsp, 0x50
            let next = globals.update.rva + code.len() + 10;
            code.extend([0xC7, 0x05]); // mov dword ptr [rip + the type blended from], 17
            code.extend(((globals.blend - next) as i32).to_le_bytes());
            code.extend(17i32.to_le_bytes());
            code.extend([0x48, 0x83, 0xC4, 0x50, 0x5E, 0xC3]); // add rsp, 0x50; pop rsi; ret
            assert!(title_read::write(
                fake.title.base + globals.update.rva,
                &code
            ));
            assert_eq!(fake.step(), -1.0, "the title alone leaves the wet type dry");
            // SAFETY: the code just written starts with the checked prologue, and nothing runs it.
            unsafe { place(fake.title.base, globals) }.unwrap();
            fake
        }

        fn put<T: Bits>(&self, rva: usize, value: T) {
            assert!(title_read::write(self.title.base + rva, value.as_bytes()));
        }

        fn rain(&self) -> f32 {
            read(self.title.base + self.title.globals.rain_override).unwrap()
        }

        /// Calls the update as the title's weather step does, coming from a dry type.
        pub(crate) fn step(&self) -> f32 {
            self.put(self.title.globals.blend, 0i32);
            // SAFETY: the code `placed` wrote, or the hook in front of it: no arguments, no result.
            let update: extern "win64" fn() =
                unsafe { std::mem::transmute(self.title.base + self.title.globals.update.rva) };
            update();
            self.rain()
        }
    }

    #[test]
    fn mission_and_cutscene_own_weather_while_forced_freeroam_stays_active() {
        let fake = FakeTitle::new();
        let (title, globals) = (&fake.title, fake.title.globals);
        let held = |prev| Blend { prev, ..DRY };
        let mut state = State::default();
        let mut tick = || {
            state.tick(title, true);
            fake.rain()
        };
        assert_eq!((title.blend(), tick()), (held(0), -1.0));
        fake.put(globals.forced, 17i32);
        assert_eq!((title.blend(), tick()), (held(17), 0.75));
        fake.put(globals.overridden, 18i32);
        assert_eq!((title.blend(), tick()), (held(18), 0.75));
        assert_eq!(
            [17, 18].map(|i| fake.world.preset(i)),
            [fake.world.dry(), fake.world.wet()]
        );

        fake.put(globals.mission, 1u8);
        assert_eq!(tick(), -1.0);
        assert_eq!(fake.world.preset(18), fake.world.dry());
        fake.put(globals.mission, 0u8);
        assert_eq!(tick(), 0.75);

        let manager = [AtomicU32::new(0), AtomicU32::new(1)];
        fake.put(globals.atmospheres, manager.as_ptr() as usize);
        assert_eq!(tick(), -1.0);
        manager[1].store(0, Ordering::Relaxed);
        assert_eq!(tick(), 0.75);
        fake.put(globals.atmospheres, usize::MAX - 3);
        assert_eq!(tick(), -1.0);
    }

    #[test]
    fn switched_off_it_still_restores_a_type_that_a_short_count_hid() {
        let fake = FakeTitle::new();
        let globals = fake.title.globals;
        let mut state = State::default();
        fake.put(globals.forced, 18i32);
        state.tick(&fake.title, true);
        fake.put(globals.type_count, 18u32);
        for _ in 0..2 {
            state.tick(&fake.title, false);
            assert_eq!(
                (fake.world.preset(18), fake.rain()),
                (fake.world.wet(), -1.0)
            );
        }
        fake.put(globals.type_count, 19u32);
        state.tick(&fake.title, false);
        assert_eq!(fake.world.preset(18), fake.world.dry());
    }

    /// The hook is placed once a process, and other tests run without it.
    #[test]
    fn the_placed_hook_runs_right_after_the_titles_update() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "rain::tests::placed"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
    }

    #[test]
    #[ignore = "run by the_placed_hook_runs_right_after_the_titles_update, in a process of its own"]
    fn placed() {
        let fake = FakeTitle::placed();
        assert!(available() && enabled());
        assert_eq!(fake.step(), 0.75, "the hook saw the type the update picked");
        assert_eq!(fake.world.preset(17), fake.world.wet());
        set(false);
        assert_eq!(fake.step(), -1.0);
        assert_eq!(fake.world.preset(17), fake.world.dry());
        set(true);
        assert_eq!(fake.step(), 0.75);
    }
}
