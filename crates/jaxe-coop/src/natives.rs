//! Calling the title's script natives.
//!
//! A native takes and returns 8-byte cells. An entity is a 16-byte reference
//! (two cells), a vector is two cells (x and y in the first, z in the second),
//! a float or an int the low half of one cell, a bool a non-zero int.
//! Headings are radians and model keys 64 bits. Every layout used here was
//! read from the handler's code in build 1.0.2.1.

use std::collections::HashMap;

use crate::table::{Code, Table, is_function_start, native_id_at, scan};

/// What a native handler is called with.
#[repr(C)]
pub struct NativeContext {
    pub args: *mut u64,
    pub ret: *mut u64,
    /// Negative asks the handler for its id instead.
    pub argc: i32,
    pub retc: i32,
}

/// A script reference to a ped, vehicle or object. All zero is "none".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EntityRef(pub [u64; 2]);

impl EntityRef {
    pub fn is_none(&self) -> bool {
        self.0 == [0, 0]
    }
}

macro_rules! natives {
    ($($name:ident),* $(,)?) => {
        /// The natives co-op calls.
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Native { $($name),* }
        impl Native {
            pub const ALL: &'static [Native] = &[$(Native::$name),*];
            pub fn name(self) -> &'static str {
                match self { $(Native::$name => stringify!($name)),* }
            }
        }
    };
}

natives!(
    PLAYER_PED_ID,
    GET_FRAME_COUNT,
    GET_ID_OF_THIS_THREAD,
    GET_ENTITY_COORDS,
    GET_ENTITY_HEADING,
    GET_ENTITY_SPEED_VECTOR,
    GET_ENTITY_MODEL,
    GET_ENTITY_HEALTH,
    IS_PED_IN_ANY_VEHICLE,
    IS_PED_WALKING,
    IS_PED_RUNNING,
    IS_PED_SPRINTING,
    DOES_ENTITY_EXIST,
    VI_CREATE_PED_ASYNC,
    DELETE_PED,
    SET_ENTITY_COORDS_NO_OFFSET,
    SET_ENTITY_HEADING,
    SET_ENTITY_VELOCITY,
    SET_ENTITY_INVINCIBLE,
    SET_ENTITY_AS_MISSION_ENTITY,
    TASK_SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
    TASK_GO_STRAIGHT_TO_COORD,
    GET_CLOCK_HOURS,
    GET_CLOCK_MINUTES,
    GET_CLOCK_SECONDS,
    SET_CLOCK_TIME,
    GET_CURR_WEATHER_STATE,
    SET_CURR_WEATHER_STATE,
    SET_WEATHER_TYPE,
    CLEAR_WEATHER_TYPE_PERSIST,
    SET_ENTITY_VISIBLE,
    SET_ENTITY_ALPHA,
    FREEZE_ENTITY_POSITION,
    GET_SCREEN_COORD_FROM_WORLD_COORD,
    REQUEST_OUTFIT_COLLECTION,
    RELEASE_OUTFIT_COLLECTION,
    COPY_PED_OUTFIT_TO_COLLECTION,
    GET_ELEMENTS_OF_OUTFIT,
    INSERT_OUTFIT_COLLECTION_ITEM,
    FETCH_OUTFIT_COLLECTION_KITS_ASYNC,
    ADD_INVENTORY_ITEM_TO_PED,
    GET_VEHICLE_PED_IS_USING,
    GET_PED_IN_VEHICLE_SEAT,
    GET_ENTITY_ROTATION,
    SET_ENTITY_ROTATION,
    VI_CREATE_VEHICLE_ASYNC,
    DELETE_VEHICLE,
    SET_PED_INTO_VEHICLE,
    SET_VEHICLE_ENGINE_ON,
    CLEAR_PED_TASKS_IMMEDIATELY,
    TASK_STAND_STILL,
    TASK_ACHIEVE_HEADING,
    IS_ENTITY_ON_SCREEN,
    SET_PED_KEEP_TASK,
    SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT,
    GET_VEHICLE_STEERING_ANGLE,
    SET_VEHICLE_OVERRIDE_CONTROL_INPUTS,
    SET_VEHICLE_CONTROL_INPUT_FLOAT,
    TRY_GET_VEHICLE_CONTROL_INPUT_VALUE,
    IS_PED_RAGDOLL,
    REQUEST_RAGDOLL_FOR_PED,
    IS_PED_SHOOTING,
    GET_CURRENT_PED_WEAPON,
    GET_PED_LAST_WEAPON_IMPACT_COORD,
    SHOOT_SINGLE_BULLET_BETWEEN_COORDS,
    IS_PED_GETTING_INTO_A_VEHICLE,
    GET_SEAT_PED_IS_TRYING_TO_ENTER,
    TASK_ENTER_VEHICLE,
    TASK_LEAVE_ANY_VEHICLE,
    BLIP_ADD_FOR_COORDS,
    BLIP_ADD_FOR_ENTITY,
    REMOVE_BLIP,
    DOES_BLIP_EXIST,
    SET_BLIP_COORDS,
    SET_BLIP_SPRITE,
    SET_BLIP_SCALE,
    IS_WAYPOINT_ACTIVE,
    GET_WAYPOINT_COORDS,
    SET_NEW_WAYPOINT_AT_COORD,
    IS_ENTITY_A_MISSION_ENTITY,
    SET_WAYPOINT_OFF,
    IS_SCREEN_FADED_OUT,
    IS_CUTSCENE_PLAYING,
    IS_PLAYER_SWITCH_IN_PROGRESS,
    GIVE_WEAPON_COLLECTION_TO_PED,
    SET_CURRENT_PED_WEAPON,
    GET_BEST_PED_WEAPON,
    REQUEST_VEHICLE_HIGH_DETAIL_MODEL,
    SET_FORCE_HD_VEHICLE,
    TASK_VEHICLE_DRIVE_STRAIGHT_TO_POINT,
    TASK_VEHICLE_TEMP_ACTION,
    GET_PED_NEARBY_PEDS,
    GET_PED_NEARBY_VEHICLES,
    SET_PED_DENSITY_MULTIPLIER_THIS_FRAME,
    SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME,
    SET_AMBIENT_PED_DENSITY_MULTIPLIER_THIS_FRAME,
    SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
    SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
    SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
    GET_ENTITY_POPULATION_TYPE,
    IS_PED_A_PLAYER,
    CLEAR_AREA_OF_PEDS,
    GET_MOD_ITEMS_ON_VEHICLE,
    ADD_MOD_ITEM_TO_VEHICLE,
    REMOVE_MOD_ITEM_FROM_VEHICLE,
    GET_VEHICLE_DIRT_LEVEL,
    SET_VEHICLE_DIRT_LEVEL,
    _GET_LAST_PLAYED_SPEECH_FOR_PED,
    _GET_PLAYING_SPEECH_CONTEXT,
    GET_AMBIENT_VOICE_NAME_HASH,
    PLAY_PED_AMBIENT_SPEECH_NATIVE,
    STOP_PED_SPEAKING,
    SET_AMBIENT_VOICE_NAME,
);

/// The arguments of one call.
#[derive(Clone, Copy)]
pub struct Args {
    cells: [u64; 16],
    len: usize,
}

impl Default for Args {
    fn default() -> Self {
        Self::new()
    }
}

impl Args {
    pub fn new() -> Self {
        Self {
            cells: [0; 16],
            len: 0,
        }
    }

    pub fn cell(mut self, value: u64) -> Self {
        self.cells[self.len] = value;
        self.len += 1;
        self
    }

    pub fn int(self, value: i32) -> Self {
        self.cell(u64::from(value as u32))
    }

    pub fn flag(self, value: bool) -> Self {
        self.cell(u64::from(value))
    }

    pub fn float(self, value: f32) -> Self {
        self.cell(u64::from(value.to_bits()))
    }

    pub fn entity(self, entity: EntityRef) -> Self {
        self.cell(entity.0[0]).cell(entity.0[1])
    }

    pub fn vec3(self, v: [f32; 3]) -> Self {
        self.cell(u64::from(v[0].to_bits()) | u64::from(v[1].to_bits()) << 32)
            .cell(u64::from(v[2].to_bits()))
    }

    /// Raw bytes as whole cells (a struct a native takes by value).
    pub fn bytes(mut self, bytes: &[u8]) -> Self {
        for chunk in bytes.chunks(8) {
            let mut cell = [0u8; 8];
            cell[..chunk.len()].copy_from_slice(chunk);
            self = self.cell(u64::from_le_bytes(cell));
        }
        self
    }

    pub fn cells(&self) -> &[u64] {
        &self.cells[..self.len]
    }
}

/// The cells a native returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ret(pub [u64; 4]);

impl Ret {
    pub fn int(&self) -> i32 {
        self.0[0] as u32 as i32
    }
    pub fn flag(&self) -> bool {
        self.0[0] as u32 != 0
    }
    pub fn float(&self) -> f32 {
        f32::from_bits(self.0[0] as u32)
    }
    pub fn u64(&self) -> u64 {
        self.0[0]
    }
    pub fn entity(&self) -> EntityRef {
        EntityRef([self.0[0], self.0[1]])
    }
    pub fn vec3(&self) -> [f32; 3] {
        [
            f32::from_bits(self.0[0] as u32),
            f32::from_bits((self.0[0] >> 32) as u32),
            f32::from_bits(self.0[1] as u32),
        ]
    }
}

/// How one native was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// Where the table says, holding its id.
    AtTable(u32),
    /// Elsewhere, by its id.
    Moved(u32),
    Missing,
}

/// Finds every native of [`Native::ALL`] in the title's code: at the table's
/// address if the handler there holds the id, else by the id anywhere.
pub fn find_all(table: &Table, code: Code<'_>, pdata: &[u8]) -> Vec<(Native, Found)> {
    let mut scanned: Option<HashMap<u64, u32>> = None;
    Native::ALL
        .iter()
        .map(|&native| {
            let Some(&(id, rva)) = table.natives.get(native.name()) else {
                return (native, Found::Missing);
            };
            if is_function_start(pdata, rva) && native_id_at(code, rva, None) == Some(id) {
                return (native, Found::AtTable(rva));
            }
            let all = scanned.get_or_insert_with(|| scan(code, pdata));
            (
                native,
                all.get(&id)
                    .map_or(Found::Missing, |&rva| Found::Moved(rva)),
            )
        })
        .collect()
}

/// The natives, bound to addresses in the running title.
pub struct Natives {
    /// Indexed by `Native as usize`; 0 where the native was not found.
    addr: Vec<usize>,
}

impl Natives {
    pub fn new(base: usize, found: &[(Native, Found)]) -> Self {
        let mut addr = vec![0; Native::ALL.len()];
        for &(native, how) in found {
            if let Found::AtTable(rva) | Found::Moved(rva) = how {
                addr[native as usize] = base + rva as usize;
            }
        }
        Self { addr }
    }

    pub fn has(&self, native: Native) -> bool {
        self.addr[native as usize] != 0
    }

    pub fn address(&self, native: Native) -> usize {
        self.addr[native as usize]
    }

    /// Calls `native`. `None` (and nothing called) if it was not found.
    ///
    /// # Safety
    /// On a game script thread, inside the title's update, with arguments of
    /// the native's own layout.
    pub unsafe fn call(&self, native: Native, args: Args) -> Option<Ret> {
        let addr = self.addr[native as usize];
        if addr == 0 {
            return None;
        }
        LAST_NATIVE.store(
            native as u32 | IN_NATIVE,
            std::sync::atomic::Ordering::Relaxed,
        );
        // SAFETY: the caller's promise.
        let ret = unsafe { call_at(addr, args) };
        LAST_NATIVE.store(native as u32, std::sync::atomic::Ordering::Relaxed);
        Some(ret)
    }
}

/// The last native called, with [`IN_NATIVE`] while it runs: read by the
/// watchdog when the game stops ticking (a freeze inside one is named).
pub static LAST_NATIVE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
pub const IN_NATIVE: u32 = 1 << 31;

/// The native's name from [`LAST_NATIVE`]'s value, and whether it was still running.
pub fn last_native() -> (&'static str, bool) {
    let v = LAST_NATIVE.load(std::sync::atomic::Ordering::Relaxed);
    let name = Native::ALL
        .get((v & !IN_NATIVE) as usize)
        .map_or("none", |n| n.name());
    (name, v & IN_NATIVE != 0)
}

/// Calls the native handler at `addr`.
///
/// # Safety
/// As [`Natives::call`], and `addr` is a native handler of the title.
pub unsafe fn call_at(addr: usize, args: Args) -> Ret {
    {
        let mut cells = args.cells;
        let mut ret = [0u64; 4];
        let mut ctx = NativeContext {
            args: cells.as_mut_ptr(),
            ret: ret.as_mut_ptr(),
            argc: args.len as i32,
            retc: 4,
        };
        // SAFETY: a native handler of the title (its id was read from its code), called as
        // the title's script VM calls it; the caller's promise covers the rest.
        unsafe {
            let handler: unsafe extern "C" fn(*mut NativeContext) = std::mem::transmute(addr);
            handler(&mut ctx);
        }
        Ret(ret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::tests::handler;

    #[test]
    fn every_native_called_is_in_the_built_in_table() {
        let table = Table::parse(crate::table::BUILT_IN).unwrap();
        for native in Native::ALL {
            assert!(
                table.natives.contains_key(native.name()),
                "{} is not in addresses.tsv",
                native.name()
            );
        }
        assert_eq!(
            table.natives.len(),
            Native::ALL.len(),
            "addresses.tsv has natives nothing calls"
        );
    }

    #[test]
    fn cells_are_laid_out_as_the_handlers_read_them() {
        let e = EntityRef([0x1111, 0x2222]);
        let args = Args::new()
            .entity(e)
            .vec3([1.0, 2.0, 3.0])
            .flag(true)
            .int(-1)
            .float(-1.0);
        assert_eq!(
            args.cells(),
            [
                0x1111,
                0x2222,
                0x4000_0000_3F80_0000,
                0x4040_0000,
                1,
                0xFFFF_FFFF,
                0xBF80_0000
            ]
        );
        let ret = Ret([0x4000_0000_3F80_0000, 0x4040_0000, 0, 0]);
        assert_eq!(ret.vec3(), [1.0, 2.0, 3.0]);
        assert_eq!(Ret([0xFFFF_FFFF_FFFF_FFFE, 0, 0, 0]).int(), -2);
        assert!(!Ret([0x1_0000_0000, 0, 0, 0]).flag());
        assert_eq!(Ret([e.0[0], e.0[1], 0, 0]).entity(), e);
        assert_eq!(
            Args::new().bytes(&[1, 2, 3, 4, 5, 6, 7, 8, 9]).cells(),
            [0x0807_0605_0403_0201, 9]
        );
    }

    #[test]
    fn natives_are_found_at_the_table_address_or_by_id() {
        // Three handlers at 0x1000, 0x1060, 0x10C0.
        let mut bytes = Vec::new();
        let mut pdata = Vec::new();
        for id in [0xAAu64, 0xBB, 0xCC] {
            let begin = 0x1000 + bytes.len() as u32;
            bytes.extend(handler(id, false));
            pdata.extend(
                [begin, begin + 0x60, 0]
                    .iter()
                    .flat_map(|v| v.to_le_bytes()),
            );
        }
        let code = Code {
            rva: 0x1000,
            bytes: &bytes,
        };
        let mut table = Table {
            build: "x".into(),
            ..Default::default()
        };
        table.natives.insert("PLAYER_PED_ID".into(), (0xAA, 0x1000)); // right
        table
            .natives
            .insert("GET_FRAME_COUNT".into(), (0xCC, 0x1060)); // another native is there
        table
            .natives
            .insert("GET_ENTITY_COORDS".into(), (0xDD, 0x10C0)); // no such id anywhere
        table
            .natives
            .insert("GET_ENTITY_HEADING".into(), (0xBB, 0x1064)); // not a function's start
        let found: HashMap<&str, Found> = find_all(&table, code, &pdata)
            .into_iter()
            .map(|(n, f)| (n.name(), f))
            .collect();
        assert_eq!(found["PLAYER_PED_ID"], Found::AtTable(0x1000));
        assert_eq!(found["GET_FRAME_COUNT"], Found::Moved(0x10C0));
        assert_eq!(found["GET_ENTITY_COORDS"], Found::Missing);
        assert_eq!(found["GET_ENTITY_HEADING"], Found::Moved(0x1060));
        assert_eq!(found["DELETE_PED"], Found::Missing);

        let natives = Natives::new(0x7000_0000, &find_all(&table, code, &pdata));
        assert!(natives.has(Native::PLAYER_PED_ID) && !natives.has(Native::DELETE_PED));
        assert_eq!(natives.address(Native::GET_FRAME_COUNT), 0x7000_10C0);
    }

    /// A stand-in handler: returns its first argument plus one, or its id.
    unsafe extern "C" fn stand_in(ctx: *mut NativeContext) {
        // SAFETY: the context `Natives::call` built.
        unsafe {
            let ctx = &*ctx;
            *ctx.ret = if ctx.argc < 0 { 0x1D } else { *ctx.args + 1 };
        }
    }

    #[test]
    fn a_call_passes_cells_and_returns_cells() {
        let mut natives = Natives::new(0, &[]);
        natives.addr[Native::GET_FRAME_COUNT as usize] = stand_in as *const () as usize;
        // SAFETY: the stand-in above.
        let ret = unsafe { natives.call(Native::GET_FRAME_COUNT, Args::new().int(41)) };
        assert_eq!(ret.map(|r| r.int()), Some(42));
        // SAFETY: not found, so nothing is called.
        assert_eq!(
            unsafe { natives.call(Native::DELETE_PED, Args::new()) },
            None
        );
    }
}
