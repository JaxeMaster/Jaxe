//! The title 1.0.2.1 only (PE timestamp 1794606036); every address is an offset in that image.
//! The hook replaces the script interpreter's first 14 bytes with `jmp [rip+0]; dq stub`; the stub ticks only on a new frame, and an outermost call, so no frame of ours is on the stack while title code runs.
//! A native that faults ends the run: only natives whose handlers were read are called.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use anyhow::{Result, bail};

use crate::geometry_probe::{self, CANDIDATES, Probe};

const TIMESTAMP: u32 = 1_794_606_036;
const SCRIPT_INTERPRET: usize = 0x3de_2550;
const SCRIPT_INTERPRET_HEAD: [u8; 19] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xD8,
    0x04, 0x00, 0x00,
];
use jaxe_mod::title::{FRAME_NUMBER, PLAYER_PED};
const TLS_SCRIPT_THREAD: usize = 0x1478;
const TLS_SCRIPT_ID: usize = 0xf38;
const TLS_VM_READY: usize = 0xf48;
/// `thread+8` is its instance; the instance's id at +0x348 (`script_call` +0x3de1f1e, +0x3de1f37).
const THREAD_INSTANCE: usize = 0x8;
/// The thread's calls under way: `script_call` adds one before the interpreter (+0x3de1fe2) and
/// takes it off after (+0x3de20a0).
const THREAD_CALLS: usize = 0x60;
const INSTANCE_ID: usize = 0x348;
/// Writes the id of the script whose thread is current, or 0 if the title does not find it.
const THIS_SCRIPT: usize = 0x4f6_1e80;
const THIS_SCRIPT_HEAD: [u8; 15] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8D, 0x7C, 0x24, 0x2C, 0x48, 0x89, 0xCE,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Native {
    PlayerPedId,
    GetEntityCoords,
    SetEntityHeading,
    FreezeEntityPosition,
    RequestCollisionAtCoord,
    HasCollisionLoadedAroundEntity,
    SetMaxWantedLevel,
    SetEntityInvincible,
    GetGameTimer,
    StartPlayerTeleport,
    UpdatePlayerTeleport,
    IsPlayerTeleportActive,
    StopPlayerTeleport,
    GetClockHours,
    GetClockMinutes,
    SetClockTime,
    SetEntityCoordsNoOffset,
    SetEntityCollision,
    GetGroundZ,
    SetCamRelative,
    GetVehiclePedIsUsing,
    SetPedIntoVehicle,
    CreateVehicle,
    SetWeatherType,
    GetWeather,
    GetHeading,
    GetWaterHeight,
    IsWaypointActive,
    GetWaypointCoords,
    GetEntityModel,
    RequestScriptSave,
    GetWantedLevel,
    ClearWantedLevel,
    AutosaveEnabled,
    GetEntityHealth,
    GetEntityMaxHealth,
    SetEntityHealth,
    SetVehicleFixed,
    GetVehicleEngineHealth,
    GetVehicleBodyHealth,
    GetVehiclePetrolTankHealth,
    SetVehicleEngineHealth,
    SetVehicleBodyHealth,
    SetVehiclePetrolTankHealth,
    GetLeftHeadlightDamaged,
    GetRightHeadlightDamaged,
    SetEntityVelocity,
    SetEntityHasGravity,
    SetEntityRotation,
    SetEntityAngularVelocity,
    SetEntityCompletelyDisableCollision,
    IsPedJumping,
    SetTimecycleModifier,
    SetTimecycleModifierStrength,
    GetTimecycleModifierIndex,
    ClearTimecycleModifier,
    SetPedCanRagdoll,
    RestorePedStamina,
    ModifyVehicleTopSpeed,
    SetVehicleCheatPowerIncrease,
    SetVehicleGravity,
    SetVehicleForwardSpeed,
    GetEntitySpeed,
    SetCamActive,
    DoesCamExist,
    SetCamCoord,
    SetCamRot,
    SetCamFov,
    IsScreenFadedIn,
    GetIsLoadingScreenActive,
    IsLoadSceneActive,
    IsGameplayCamRendering,
    IsCutscenePlaying,
    IsPlayerSwitchInProgress,
    GetFinalRenderedCamCoord,
    GetFinalRenderedCamRot,
    SetTimeScale,
    SetWindSpeed,
    SetEntityVisible,
    IsEntityVisible,
    SetPedDensityThisFrame,
    SetScenarioPedDensityThisFrame,
    SetVehicleDensityThisFrame,
    SetRandomVehicleDensityThisFrame,
    SetParkedVehicleDensityThisFrame,
    ClearArea,
    ClearAreaOfPeds,
    ClearAmbientRoadPopulation,
    ProbeRay,
    ProbeSweep,
    ProbeResult,
    SeatOccupant,
    IsPlayerInteractiveFocusing,
    IsThisModelAHeli,
    IsThisModelAPlane,
    GetSelectedPedWeapon,
    RightHandEntity,
    LeftHandEntity,
    HasNitrous,
}

/// The last four are the engine's own teleport; their ids were read in their handlers, which have the usual shape.
pub(crate) const NATIVES: [(Native, &str, u64, usize); 16] = [
    (
        Native::PlayerPedId,
        "PLAYER_PED_ID",
        0x6471_F11F_F69D_8A77,
        0x450_4480,
    ),
    (
        Native::GetEntityCoords,
        "GET_ENTITY_COORDS",
        0x6C66_0BB2_5792_A0F9,
        0x3c0_9d00,
    ),
    (
        Native::SetEntityHeading,
        "SET_ENTITY_HEADING",
        0xBA3B_9AE4_30D4_63F9,
        0x3c1_3b80,
    ),
    (
        Native::FreezeEntityPosition,
        "FREEZE_ENTITY_POSITION",
        0x294E_68AB_8261_0485,
        0x3c0_8a00,
    ),
    (
        Native::RequestCollisionAtCoord,
        "REQUEST_COLLISION_AT_COORD",
        0x9D5F_CC36_F5C8_DF0E,
        0x446_9e80,
    ),
    (
        Native::HasCollisionLoadedAroundEntity,
        "HAS_COLLISION_LOADED_AROUND_ENTITY",
        0xAD46_30A3_414E_9FF6,
        0x3c0_ce60,
    ),
    (
        Native::SetMaxWantedLevel,
        "SET_MAX_WANTED_LEVEL",
        0x11DC_91E6_D75B_42D3,
        0x3e9_0b70,
    ),
    (
        Native::SetEntityInvincible,
        "SET_ENTITY_INVINCIBLE",
        0x3BD9_0347_5A3C_78C9,
        0x3c1_4370,
    ),
    (
        Native::GetGameTimer,
        "GET_GAME_TIMER",
        0x582C_0998_B098_1713,
        0x3e8_5810,
    ),
    (
        Native::StartPlayerTeleport,
        "START_PLAYER_TELEPORT",
        0xA122_59A4_2077_DD3A,
        0x450_9330,
    ),
    (
        Native::UpdatePlayerTeleport,
        "UPDATE_PLAYER_TELEPORT",
        0x8D34_043E_3C62_31B9,
        0x450_ac70,
    ),
    (
        Native::IsPlayerTeleportActive,
        "IS_PLAYER_TELEPORT_ACTIVE",
        0x787C_014A_F7A1_1514,
        0x450_3460,
    ),
    (
        Native::StopPlayerTeleport,
        "STOP_PLAYER_TELEPORT",
        0xB99F_E417_F7A7_479E,
        0x450_93d0,
    ),
    (
        Native::GetClockHours,
        "GET_CLOCK_HOURS",
        0x3D4E_6E66_37D3_0DF7,
        0x3cd_0e10,
    ),
    (
        Native::GetClockMinutes,
        "GET_CLOCK_MINUTES",
        0x47DC_2440_B1E9_DDCE,
        0x3cd_0e60,
    ),
    (
        Native::SetClockTime,
        "SET_CLOCK_TIME",
        0x04D2_1127_C5AD_3A60,
        0x3cd_69a0,
    ),
];

const DOWNTOWN_NATIVES: [(Native, &str, u64, usize); 8] = [
    (
        Native::SetEntityCoordsNoOffset,
        "SET_ENTITY_COORDS_NO_OFFSET",
        0x53E2_5C7A_DC65_CCAE,
        0x3C1_36D0,
    ),
    (
        Native::SetEntityCollision,
        "SET_ENTITY_COLLISION",
        0xF6BA_C473_0990_7DF6,
        0x3C1_34D0,
    ),
    (
        Native::GetGroundZ,
        "GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD",
        0x9CE6_1954_D5D6_3565,
        0x3E8_5910,
    ),
    (
        Native::SetCamRelative,
        "_0x9DE5429C2D9AB686 (camera heading, pitch, rate)",
        0x9DE5_429C_2D9A_B686,
        0x3CC_DBD0,
    ),
    (
        Native::GetVehiclePedIsUsing,
        "GET_VEHICLE_PED_IS_USING",
        0xE5D1_5782_9F6B_52FE,
        0x4BF_5050,
    ),
    (
        Native::SetPedIntoVehicle,
        "SET_PED_INTO_VEHICLE",
        0x61E3_F9C2_08A4_F29D,
        0x4BF_8EA0,
    ),
    (
        Native::CreateVehicle,
        "VI_CREATE_VEHICLE_ASYNC",
        0xE964_9529_58DE_F7B3,
        0x4A8_0260,
    ),
    (
        Native::SetWeatherType,
        "SET_WEATHER_TYPE",
        0x01F6_A4A5_A6E8_B0E5,
        0x3E9_20D0,
    ),
];
const MENU_NATIVES: [(Native, &str, u64, usize); 39] = [
    (Native::IsWaypointActive, "IS_WAYPOINT_ACTIVE", 0x3954_A11B_DFD4_E440, 0x44C_0DE0),
    (Native::GetWaypointCoords, "_GET_WAYPOINT_COORDS", 0x3C08_78C4_D64C_F2F8, 0x44B_E440),
    (Native::GetEntityModel, "GET_ENTITY_MODEL", 0x6DEF_2C9A_2589_560C, 0x3C0_A460),
    (Native::GetWeather, "GET_NEXT_WEATHER_TYPE_HASH_NAME", 0x09D5_557C_AEFD_E2C9, 0x3E8_6810),
    (Native::GetHeading, "GET_ENTITY_HEADING", 0x91D0_AAF8_3DCF_226A, 0x3C0_9ED0),
    (Native::GetWaterHeight, "GET_WATER_HEIGHT_NO_WAVES", 0x5D9D_3FC0_230C_96F5, 0x4A8_7930),
    (Native::RequestScriptSave, "REQUEST_SCRIPT_SAVE", 0xC558_FB94_2845_F764, 0x446_1180),
    (
        Native::GetWantedLevel,
        "GET_PLAYER_WANTED_LEVEL",
        0xF674_0262_543A_CD06,
        0x3E8_85A0,
    ),
    (
        Native::ClearWantedLevel,
        "CLEAR_PLAYER_WANTED_LEVEL",
        0x6D73_8559_B1B4_6693,
        0x3E8_3400,
    ),
    (
        Native::AutosaveEnabled,
        "SAVEGAME_IS_AUTOSAVE_ENABLED",
        0x3CFB_9100_DA26_9303,
        0x446_1D20,
    ),
    (
        Native::GetEntityHealth,
        "GET_ENTITY_HEALTH",
        0x158C3F087DC97878,
        0x3C09F50,
    ),
    (
        Native::GetEntityMaxHealth,
        "GET_ENTITY_MAX_HEALTH",
        0x92E8F3C3EA28A89F,
        0x3C0A3E0,
    ),
    (
        Native::SetEntityHealth,
        "SET_ENTITY_HEALTH",
        0x742054EA53D89812,
        0x3C13BE0,
    ),
    (
        Native::SetVehicleFixed,
        "SET_VEHICLE_FIXED",
        0x562E51A9867EED7D,
        0x4A93300,
    ),
    (
        Native::GetVehicleEngineHealth,
        "GET_VEHICLE_ENGINE_HEALTH",
        0xBC4DDF7E6F240053,
        0x4A865D0,
    ),
    (
        Native::GetVehicleBodyHealth,
        "GET_VEHICLE_BODY_HEALTH",
        0x81CC3E91BDEEC47A,
        0x4A86150,
    ),
    (
        Native::GetVehiclePetrolTankHealth,
        "GET_VEHICLE_PETROL_TANK_HEALTH",
        0x92AF6741E1A564CA,
        0x4A87020,
    ),
    (
        Native::SetVehicleEngineHealth,
        "SET_VEHICLE_ENGINE_HEALTH",
        0x74B9AB107423A466,
        0x4A93100,
    ),
    (
        Native::SetVehicleBodyHealth,
        "SET_VEHICLE_BODY_HEALTH",
        0x0D73985FAA33551B,
        0x4A91FD0,
    ),
    (
        Native::SetVehiclePetrolTankHealth,
        "SET_VEHICLE_PETROL_TANK_HEALTH",
        0x1C4136B3954D6E71,
        0x4A94170,
    ),
    (
        Native::GetLeftHeadlightDamaged,
        "GET_IS_LEFT_VEHICLE_HEADLIGHT_DAMAGED",
        0x91C3DD274DB23C2B,
        0x4A838A0,
    ),
    (
        Native::GetRightHeadlightDamaged,
        "GET_IS_RIGHT_VEHICLE_HEADLIGHT_DAMAGED",
        0xBC956B2BF73179A5,
        0x4A83900,
    ),
    // Noclip and Player/Vehicle submenus: ids and handlers verified in 1.0.2.1.
    (Native::SetEntityVelocity, "SET_ENTITY_VELOCITY", 0x9169_2E90_E366_4484, 0x3C1_4F10),
    (Native::SetEntityHasGravity, "SET_ENTITY_HAS_GRAVITY", 0x5EF7_C058_F312_48D7, 0x3C1_3B20),
    (Native::SetEntityRotation, "SET_ENTITY_ROTATION", 0x0121_BBE1_6337_CEB2, 0x3C1_4D00),
    (Native::SetEntityAngularVelocity, "SET_ENTITY_ANGULAR_VELOCITY", 0x6C02_4422_F1CA_C1EA, 0x3C1_2E90),
    (
        Native::SetEntityCompletelyDisableCollision,
        "SET_ENTITY_COMPLETELY_DISABLE_COLLISION",
        0xB7EC_78A5_1FA7_F137,
        0x3C1_3540,
    ),
    (Native::IsPedJumping, "IS_PED_JUMPING", 0xFF5F_4068_3125_43A6, 0x4BD_0EA0),
    (Native::SetPedCanRagdoll, "SET_PED_CAN_RAGDOLL", 0xA95A_B1D5_4ED7_C88F, 0x4BD_83B0),
    (Native::RestorePedStamina, "_RESTORE_PED_STAMINA", 0x7640_5DE0_98A9_7F2F, 0x4BD_54C0),
    (Native::ModifyVehicleTopSpeed, "MODIFY_VEHICLE_TOP_SPEED", 0x8B35_3295_CA52_6C73, 0x4A8_BE20),
    (
        Native::SetVehicleCheatPowerIncrease,
        "SET_VEHICLE_CHEAT_POWER_INCREASE",
        0xAD41_E5E7_3182_066B,
        0x4A9_2630,
    ),
    (Native::SetVehicleGravity, "SET_VEHICLE_GRAVITY", 0x588A_DBCC_60B3_3179, 0x4A9_34E0),
    (Native::SetVehicleForwardSpeed, "SET_VEHICLE_FORWARD_SPEED", 0x60ED_0918_0606_D50B, 0x4A9_33C0),
    (Native::GetEntitySpeed, "GET_ENTITY_SPEED", 0x5ACC_207E_0494_5AEF, 0x3C0_A900),
    // +0x3c16530 -> +0x3c23680 resolves the hash, installs its index immediately,
    // and clears the pending transition. The transition native only queues it.
    (Native::SetTimecycleModifier, "SET_TIMECYCLE_MODIFIER", 0xDF6B_189F_EBC2_F881, 0x3C1_6530),
    (Native::SetTimecycleModifierStrength, "SET_TIMECYCLE_MODIFIER_STRENGTH", 0x3AB3_C0C8_0248_B363, 0x3C1_6580),
    (Native::GetTimecycleModifierIndex, "GET_TIMECYCLE_MODIFIER_INDEX", 0x6C1D_4C2C_58FA_C6BD, 0x3C0_C9D0),
    (Native::ClearTimecycleModifier, "CLEAR_TIMECYCLE_MODIFIER", 0x29CB_6E04_F1C0_B50D, 0x3C0_66F0),
];
const FLIGHT_NATIVES: [(Native, &str, u64, usize); 5] = [
    (Native::SetCamActive, "SET_CAM_ACTIVE", 0x9EC7_FF37_78D6_A435, 0x3CD_64A0),
    (Native::DoesCamExist, "DOES_CAM_EXIST", 0x89B0_28FB_EAC5_2BA8, 0x3CD_0250),
    (Native::SetCamCoord, "SET_CAM_COORD", 0x611B_6219_0611_82BE, 0x3CD_6540),
    (Native::SetCamRot, "SET_CAM_ROT", 0xF528_78E6_9C20_597E, 0x3CD_67E0),
    (Native::SetCamFov, "SET_CAM_FOV", 0x7726_2BD6_D899_91A6, 0x3CD_6640),
];
const LOADING_NATIVES: [(Native, &str, u64, usize); 3] = [
    (Native::IsScreenFadedIn, "IS_SCREEN_FADED_IN", 0x0430_B50D_C806_5BD9, 0x3CD_48C0),
    (Native::GetIsLoadingScreenActive, "GET_IS_LOADING_SCREEN_ACTIVE", 0x6F9A_64F3_8E2B_40A7, 0x3CC_E040),
    (Native::IsLoadSceneActive, "IS_LOAD_SCENE_ACTIVE", 0x3888_A0D5_30BA_20AF, 0x445_FA10),
];
const STARTUP_NATIVES: [(Native, &str, u64, usize); 3] = [
    (Native::IsGameplayCamRendering, "IS_GAMEPLAY_CAM_RENDERING", 0xB7CB_1BED_799F_158E, 0x3CD_4260),
    (Native::IsCutscenePlaying, "_IS_CUTSCENE_PLAYING", 0x5729_0336_25ED_A6F2, 0x4BF_56C0),
    (Native::IsPlayerSwitchInProgress, "IS_PLAYER_SWITCH_IN_PROGRESS", 0xAD68_86E2_12DF_34E0, 0x445_FE00),
];
// The camera frame generation is given (`display.frame_generation`): ids and handlers as ScriptHook VI's NativeDB has
// them for 1.0.2.1 ("corroborated"), each `mov rcx, id` found once in the executable, in its handler.
const CAMERA_NATIVES: [(Native, &str, u64, usize); 2] = [
    (Native::GetFinalRenderedCamCoord, "GET_FINAL_RENDERED_CAM_COORD", 0x13D4_BE90_ACAD_1FDA, 0x3CD_2F10),
    (Native::GetFinalRenderedCamRot, "GET_FINAL_RENDERED_CAM_ROT", 0x7A22_D935_9FD9_7A42, 0x3CD_3090),
];
// The world hold (`route/hold.rs`): ids and handlers as ScriptHook VI's NativeDB has them for 1.0.2.1, all
// "corroborated" but SET_PED_DENSITY_MULTIPLIER_THIS_FRAME ("inferred-medium"); CLEAR_AREA's flag is the one
// the NativeDB saw remove vehicles in game. SET_WIND_SPEED's handler (+0x3e950c0) drops the override for a
// negative speed. CLEAR_AREA_OF_PEDS reads the vector in two cells, the radius and three flags (+0x4bc77d0);
// _CLEAR_AMBIENT_ROAD_POPULATION reads nothing (+0x44fd090).
const WORLD_NATIVES: [(Native, &str, u64, usize); 12] = [
    (Native::SetTimeScale, "SET_TIME_SCALE", 0xAF7A_B7A9_697D_509F, 0x3E9_1720),
    (Native::SetWindSpeed, "SET_WIND_SPEED", 0x23FB_5660_2FF3_D27D, 0x3E9_21A0),
    (Native::SetEntityVisible, "SET_ENTITY_VISIBLE", 0x37B2_7ED0_E86B_4B03, 0x3C1_4F80),
    (Native::IsEntityVisible, "IS_ENTITY_VISIBLE", 0x805B_FB35_0036_9134, 0x3C0_E7D0),
    (Native::SetPedDensityThisFrame, "SET_PED_DENSITY_MULTIPLIER_THIS_FRAME", 0x20E1_0293_D13A_DD21, 0x4BD_8960),
    (
        Native::SetScenarioPedDensityThisFrame,
        "SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME",
        0x5E3F_C767_85AA_9EBC,
        0x4BD_B5E0,
    ),
    (Native::SetVehicleDensityThisFrame, "SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME", 0x03D8_4ECC_9F9C_8B14, 0x4A9_2990),
    (
        Native::SetRandomVehicleDensityThisFrame,
        "SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
        0x6F1E_15F3_E06E_2BBB,
        0x4A9_0FD0,
    ),
    (
        Native::SetParkedVehicleDensityThisFrame,
        "SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
        0xC729_E2B5_0120_5689,
        0x4A9_08C0,
    ),
    (Native::ClearArea, "CLEAR_AREA", 0x1588_2A4E_C477_D569, 0x3E8_2F40),
    (Native::ClearAreaOfPeds, "CLEAR_AREA_OF_PEDS", 0x13EF_4B1E_67AE_2185, 0x4BC_77D0),
    (
        Native::ClearAmbientRoadPopulation,
        "_CLEAR_AMBIENT_ROAD_POPULATION",
        0xAA02_2C2D_AAC9_1D0E,
        0x44F_D090,
    ),
];
// The player tick uses this whole group whenever keyboard and mouse are enabled.
const RICO_NATIVES: [(Native, &str, u64, usize); 8] = [
    (Native::SeatOccupant, "GET_PED_IN_VEHICLE_SEAT", 0x8F49_AC99_44BF_22DD, 0x4A8_5110),
    (Native::IsPlayerInteractiveFocusing, "_IS_PLAYER_INTERACTIVE_FOCUSING", 0xF8F7_1B7D_E5AE_4019, 0x450_32B0),
    (Native::IsThisModelAHeli, "IS_THIS_MODEL_A_HELI", 0x6241_EB3F_464A_92E9, 0x4A8_98A0),
    (Native::IsThisModelAPlane, "IS_THIS_MODEL_A_PLANE", 0x5350_7852_9427_C5E3, 0x4A8_9960),
    (Native::HasNitrous, "_HAS_NITROUS", 0xCAC4_3A3D_F623_52DD, 0x4A8_8170),
    (Native::GetSelectedPedWeapon, "GET_SELECTED_PED_WEAPON", 0xA8FE_D254_7BDA_3A0F, 0x4A8_5C40),
    (Native::RightHandEntity, "_GET_ENTITY_ATTACHED_TO_PED_RIGHT_HAND", 0x562E_4C2A_72A2_0A2F, 0x3C0_9990),
    (Native::LeftHandEntity, "_GET_ENTITY_ATTACHED_TO_PED_LEFT_HAND", 0xECDA_45FE_2912_BC38, 0x3C0_9920),
];

const TOTAL_NATIVES: usize = NATIVES.len()
    + DOWNTOWN_NATIVES.len()
    + MENU_NATIVES.len()
    + FLIGHT_NATIVES.len()
    + LOADING_NATIVES.len()
    + STARTUP_NATIVES.len()
    + CAMERA_NATIVES.len()
    + WORLD_NATIVES.len()
    + CANDIDATES.len()
    + RICO_NATIVES.len();

fn native_labels() -> impl Iterator<Item = (Native, &'static str)> {
    NATIVES
        .iter()
        .chain(&DOWNTOWN_NATIVES)
        .chain(&MENU_NATIVES)
        .chain(&FLIGHT_NATIVES)
        .chain(&LOADING_NATIVES)
        .chain(&STARTUP_NATIVES)
        .chain(&CAMERA_NATIVES)
        .chain(&WORLD_NATIVES)
        .chain(&CANDIDATES)
        .chain(&RICO_NATIVES)
        .map(|&(native, name, _, _)| (native, name))
}

fn native_name(index: usize) -> &'static str {
    native_labels()
        .find_map(|(native, name)| (native as usize == index).then_some(name))
        .unwrap_or("?")
}

/// The offsets `i` in `code` where `48 B9 <8-byte id>` (`mov rcx, id`) starts, in order, with the id inside `code`.
fn mov_rcx_id_sites(code: &[u8]) -> impl Iterator<Item = usize> + '_ {
    // A candidate at `i` needs 8 more bytes: `i + 10 <= code.len()`, so the search ends 8 bytes
    // before the end of `code`.
    let searched = &code[..code.len().saturating_sub(8)];
    memchr::memmem::find_iter(searched, &[0x48, 0xB9])
}

/// An id counts when `48 B9 <id>` (`mov rcx, id`) is in `.text` exactly once, in a function that starts with the handlers' shape.
pub(crate) fn find_handlers(
    image: &[u8],
    text: std::ops::Range<usize>,
    functions: &[(u32, u32)],
    ids: &[u64],
) -> Vec<Result<usize, String>> {
    let mut hits: Vec<Vec<usize>> = vec![Vec::new(); ids.len()];
    let code = &image[text.clone()];
    for i in mov_rcx_id_sites(code) {
        let value = u64::from_le_bytes(code[i + 2..i + 10].try_into().unwrap_or_default());
        if let Some(n) = ids.iter().position(|&id| id == value) {
            hits[n].push(text.start + i);
        }
    }
    hits.into_iter()
        .zip(ids)
        .map(|(sites, id)| {
            let [site] = sites[..] else {
                return Err(format!("id {id:#018x}: `mov rcx, id` found {} times, not once", sites.len()));
            };
            let at = functions.partition_point(|&(begin, _)| begin as usize <= site);
            let Some(&(begin, end)) = at.checked_sub(1).and_then(|k| functions.get(k)) else {
                return Err(format!("id {id:#018x} at +{site:#x}: in no function of .pdata"));
            };
            if site >= end as usize {
                return Err(format!("id {id:#018x} at +{site:#x}: in no function of .pdata"));
            }
            let start = begin as usize;
            if handler_shape(image, start, site) {
                Ok(start)
            } else {
                Err(format!("id {id:#018x} at +{site:#x}: its function +{start:#x} does not start as a native's handler"))
            }
        })
        .collect()
}

/// Every verified `(id, handler_rva)` in `.text` whose `48 B9 <id>` (`mov rcx, id`)
/// appears once and sits inside a `.pdata` function with the native handler prologue.
pub(crate) fn discover_all_handlers(
    image: &[u8],
    text: std::ops::Range<usize>,
    functions: &[(u32, u32)],
) -> std::collections::HashMap<u64, usize> {
    let text_start = text.start;
    let Some(code) = image.get(text) else {
        return std::collections::HashMap::new();
    };
    let mut sites: std::collections::HashMap<u64, Option<usize>> =
        std::collections::HashMap::new();
    for i in mov_rcx_id_sites(code) {
        let id = u64::from_le_bytes(code[i + 2..i + 10].try_into().unwrap_or_default());
        if id != 0 {
            let site = text_start + i;
            sites
                .entry(id)
                .and_modify(|slot| *slot = None)
                .or_insert(Some(site));
        }
    }
    let mut handlers = std::collections::HashMap::new();
    for (id, site) in sites {
        let Some(site) = site else { continue };
        let at = functions.partition_point(|&(begin, _)| begin as usize <= site);
        let Some(&(begin, end)) = at.checked_sub(1).and_then(|k| functions.get(k)) else {
            continue;
        };
        if site >= end as usize {
            continue;
        }
        let start = begin as usize;
        if handler_shape(image, start, site) {
            handlers.insert(id, start);
        }
    }
    handlers
}

/// `mov r, rcx` (`48 89 C8+r`) is absent in STOP_PLAYER_TELEPORT; the `js` goes to the `mov rax, [r]` (`48 8B`) 3 bytes before `site`.
fn handler_shape(image: &[u8], start: usize, site: usize) -> bool {
    let Some(head) = start.checked_add(40).and_then(|end| image.get(start..end)) else {
        return false;
    };
    (0..24).any(|k| {
        if head[k..k + 4] != [0x83, 0x79, 0x10, 0x00] {
            return false;
        }
        let j = if head[k + 4] == 0x48 && head[k + 5] == 0x89 && head[k + 6] & 0xF8 == 0xC8 {
            k + 7
        } else {
            k + 4
        };
        let target = match head[j] {
            0x78 => (start + j + 2).wrapping_add_signed(isize::from(head[j + 1] as i8)),
            0x0F if head[j + 1] == 0x88 => {
                let rel = i32::from_le_bytes(head[j + 2..j + 6].try_into().unwrap_or_default());
                (start + j + 6).wrapping_add_signed(rel as isize)
            }
            _ => return false,
        };
        target.checked_add(3) == Some(site) && image.get(target..target + 2) == Some(&[0x48, 0x8B][..])
    })
}

pub(crate) fn functions(base: usize, pdata: &jaxe_pe::SectionInfo) -> Vec<(u32, u32)> {
    let count = pdata.virtual_size as usize / 12;
    // SAFETY: `.pdata` is part of the mapped image, `count` entries of 12 bytes.
    let words =
        unsafe { std::slice::from_raw_parts((base + pdata.rva as usize) as *const u32, count * 3) };
    let mut all: Vec<(u32, u32)> = words
        .as_chunks::<3>()
        .0
        .iter()
        .map(|w| (w[0], w[1]))
        .filter(|&(b, e)| b != 0 && e > b)
        .collect();
    all.sort_unstable();
    all
}

const D_FRAME_AT: usize = 0x00;
const D_LAST_FRAME: usize = 0x08;
const D_STILL: usize = 0x0C;
const D_TICK: usize = 0x10;
const D_FUNCTION: usize = 0x20;
const D_UNWIND: usize = 0x30;
const C_TRAMPOLINE: usize = 21;
const C_SLOW: usize = 0x40;
const PAGE: usize = 0x1000;
const SLOW_PROLOGUE: u8 = 17;

pub(crate) struct Stub {
    code: usize,
    target: usize,
}

impl Stub {

    unsafe fn build_with_head(
        target: usize,
        frame_at: usize,
        tick: usize,
        head_len: usize,
    ) -> Result<Stub> {
        if !(14..=C_SLOW - C_TRAMPOLINE - 14).contains(&head_len) {
            bail!("script hook prologue does not fit the trampoline");
        }
        // The stub is assembled for its code at offset 0 and its data page at `PAGE`: every jump and
        // load in it is relative to itself, so the kernel may put the mapping where it likes.
        let (code, data) = (0usize, PAGE);
        // SAFETY: the caller checked this exact prologue and its mapped bounds.
        let moved = unsafe { std::slice::from_raw_parts(target as *const u8, head_len) };
        let mut c = Vec::with_capacity(256);
        let rip_to = |c: &Vec<u8>, len_after: usize, to: usize| {
            ((to as i64) - ((code + c.len() + len_after) as i64)) as i32
        };
        c.extend([0x48, 0x8B, 0x05]);
        c.extend(rip_to(&c, 4, data + D_FRAME_AT).to_le_bytes());
        c.extend([0x8B, 0x00, 0x3B, 0x05]);
        c.extend(rip_to(&c, 4, data + D_LAST_FRAME).to_le_bytes());
        c.extend([0x0F, 0x85]);
        c.extend(rip_to(&c, 4, code + C_SLOW).to_le_bytes());
        debug_assert_eq!(c.len(), C_TRAMPOLINE);
        c.extend_from_slice(moved);
        c.extend([0xFF, 0x25, 0, 0, 0, 0]);
        c.extend(((target + head_len) as u64).to_le_bytes());
        c.resize(C_SLOW, 0xCC);
        c.extend([0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53]);
        c.extend([0x48, 0x81, 0xEC, 0x88, 0, 0, 0]);
        debug_assert_eq!(c.len(), C_SLOW + usize::from(SLOW_PROLOGUE));
        for (n, modrm) in [0x44u8, 0x4C, 0x54, 0x5C, 0x64, 0x6C]
            .into_iter()
            .enumerate()
        {
            c.extend([0x0F, 0x11, modrm, 0x24, 0x20 + 0x10 * n as u8]);
        }
        c.extend([0x48, 0x8B, 0x8C, 0x24, 0xB0, 0, 0, 0]);
        c.extend([0xFF, 0x15]);
        c.extend(rip_to(&c, 4, data + D_TICK).to_le_bytes());
        for (n, modrm) in [0x44u8, 0x4C, 0x54, 0x5C, 0x64, 0x6C]
            .into_iter()
            .enumerate()
        {
            c.extend([0x0F, 0x10, modrm, 0x24, 0x20 + 0x10 * n as u8]);
        }
        c.extend([0x48, 0x81, 0xC4, 0x88, 0, 0, 0]);
        c.extend([0x41, 0x5B, 0x41, 0x5A, 0x41, 0x59, 0x41, 0x58, 0x5A, 0x59]);
        c.push(0xE9);
        c.extend(rip_to(&c, 4, code + C_TRAMPOLINE).to_le_bytes());
        let slow_end = c.len();
        // The slow part's unwind data: version 1, no handler, the prologue's codes from the last.
        let mut unwind = vec![1u8, SLOW_PROLOGUE, 8, 0];
        unwind.extend([SLOW_PROLOGUE, 0x01, 0x88 / 8, 0]);
        for (end, reg) in [(10u8, 11u8), (8, 10), (6, 9), (4, 8), (2, 2), (1, 1)] {
            unwind.extend([end, reg << 4]);
        }
        if c.len() > PAGE {
            bail!("script hook stub is longer than its page");
        }
        let (code, data) = jaxe_linux::mem::code_with_data(&c, PAGE)
            .map(|(code, data)| (code.as_ptr() as usize, data.as_ptr() as usize))
            .map_err(|e| anyhow::anyhow!("mapping the script hook's stub failed: {e}"))?;
        debug_assert_eq!(data, code + PAGE);
        // SAFETY: the data page is ours and writable; the code was written and sealed by the mapping.
        unsafe {
            ((data + D_FRAME_AT) as *mut u64).write(frame_at as u64);
            ((data + D_LAST_FRAME) as *mut u32).write(0);
            ((data + D_STILL) as *mut u32).write(0);
            ((data + D_TICK) as *mut u64).write(tick as u64);
            let entry = (data + D_FUNCTION) as *mut [u32; 3];
            entry.write([C_SLOW as u32, slow_end as u32, (PAGE + D_UNWIND) as u32]);
            std::ptr::copy_nonoverlapping(
                unwind.as_ptr(),
                (data + D_UNWIND) as *mut u8,
                unwind.len(),
            );
        }
        // SAFETY: the entry and its unwind data are in the data page, which is never unmapped.
        if !unsafe { jaxe_loader::add_function_table((data + D_FUNCTION) as *const jaxe_loader::RuntimeFunction, 1, code as u64) } {
            bail!("registering the script hook stub's unwind data failed");
        }
        Ok(Stub { code, target })
    }

    pub(crate) fn entry(&self) -> usize {
        self.code
    }

    pub(crate) fn last_frame(&self) -> &'static AtomicU32 {
        // SAFETY: the data page lives as long as the process; 4-byte aligned.
        unsafe { AtomicU32::from_ptr((self.code + PAGE + D_LAST_FRAME) as *mut u32) }
    }

    /// No more ticks: the stub compares a cell that stays 0 with the last frame, set to 0.
    pub(crate) fn hold(&self) {
        let data = self.code + PAGE;
        self.last_frame().store(0, Ordering::Relaxed);
        // SAFETY: our data page; an aligned 8-byte store, which the stub reads whole.
        unsafe {
            AtomicUsize::from_ptr((data + D_FRAME_AT) as *mut usize)
                .store(data + D_STILL, Ordering::Release)
        };
    }

    /// # Safety
    /// No thread runs the target's first 14 bytes meanwhile (no title thread runs yet).
    pub(crate) unsafe fn patch(&self) -> Result<()> {
        let mut jump = [0xFF, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        jump[6..].copy_from_slice(&(self.code as u64).to_le_bytes());
        // SAFETY: the target's 14 bytes are code of a mapped image (or a test's page).
        unsafe { jaxe_linux::mem::patch(self.target, 14, |bytes| bytes.copy_from_slice(&jump)) }
            .map_err(|e| anyhow::anyhow!("making the script call writable failed: {e}"))
    }
}

struct Hook {
    base: usize,
    size: usize,
    script_lock: bool,
    stub: Stub,
    handlers: [usize; TOTAL_NATIVES],
    downtown: bool,
    /// The natives that read the player's seat are bound (`vehicle_seat.rs`).
    seat: bool,
    flight: bool,
    /// The camera natives are bound: each tick gives frame generation the rendered camera.
    camera: bool,
    probe: Option<std::sync::Mutex<Probe>>,
}

static HOOK: OnceLock<Hook> = OnceLock::new();

pub(crate) fn process_ms() -> u128 {
    process_us() / 1000
}
pub(crate) fn process_us() -> u128 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_micros()
}
static BUSY: AtomicBool = AtomicBool::new(false);
static TICKED: AtomicU32 = AtomicU32::new(0);
static SKIPPED: AtomicU32 = AtomicU32::new(0);

static IN_NATIVE: AtomicUsize = AtomicUsize::new(0);
static TICK_SINCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static NATIVE_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TICK_TID: AtomicU32 = AtomicU32::new(0);
static TICK_ENDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Copy)]
struct Moment {
    native: usize,
    native_us: u64,
    tick_since_ms: u64,
    tick_ended_us: u64,
    ticks: u32,
    tid: u32,
}

impl Moment {
    fn line(self, now_us: u64, fault_tid: u32) -> String {
        let ms = |us: u64| now_us.saturating_sub(us) as f64 / 1000.0;
        let (tid, ticks) = (self.tid, self.ticks);
        let doing = if self.native != 0 {
            let name = native_name(self.native - 1);
            let call = ms(self.native_us);
            format!("{name} in call for {call:.1} ms on thread {tid}")
        } else if self.tick_since_ms != 0 {
            let since = ms((self.tick_since_ms - 1) * 1000);
            format!("no native in call, tick {ticks} under way for {since:.1} ms on thread {tid}")
        } else if self.tick_ended_us != 0 {
            let ago = ms(self.tick_ended_us - 1);
            format!("no native in call, tick {ticks} ended {ago:.1} ms ago on thread {tid}")
        } else {
            "no tick of ours yet".to_owned()
        };
        let tick = if self.native != 0 {
            format!(", tick {ticks}")
        } else {
            String::new()
        };
        format!("[seh] script hook: {doing} (the fault is on thread {fault_tid}){tick}\n")
    }
}

/// Reads atomics only and takes no lock, as it runs inside the report.
pub(crate) fn at_fault() -> Option<String> {
    HOOK.get()?;
    let moment = Moment {
        native: IN_NATIVE.load(Ordering::Acquire),
        native_us: NATIVE_US.load(Ordering::Relaxed),
        tick_since_ms: TICK_SINCE.load(Ordering::Relaxed),
        tick_ended_us: TICK_ENDED.load(Ordering::Relaxed),
        ticks: TICKED.load(Ordering::Relaxed),
        tid: TICK_TID.load(Ordering::Relaxed),
    };
    Some(moment.line(process_us() as u64, jaxe_linux::thread::tid()))
}

/// A tick or native call that has not returned for 5 s, or the title's frame number standing for 5 s, is a stall (the title's own watchdog ends the process 30 s into a freeze).
fn watch(base: usize) {
    let spawned = jaxe_linux::thread::spawn(jaxe_linux::thread::Class::Background, "jaxe-script-watch", 0, move || {
        let (mut frame_was, mut same_since, mut told) = (0u32, process_ms(), false);
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let now = process_ms();
            // SAFETY: the title's frame number, in `.data`.
            let frame = unsafe { ((base + FRAME_NUMBER) as *const u32).read_volatile() };
            if frame != frame_was {
                (frame_was, same_since, told) = (frame, now, false);
                continue;
            }
            if told || now - same_since < 5000 || frame == 0 {
                continue;
            }
            told = true;
            let since = TICK_SINCE.load(Ordering::Relaxed);
            let native = IN_NATIVE.load(Ordering::Relaxed);
            let inside = match (since, native) {
                (0, _) => "no tick of ours under way".to_owned(),
                (t, 0) => format!("a tick of ours under way for {} ms, not in a native", now.saturating_sub(u128::from(t - 1))),
                (t, n) => format!("a tick of ours under way for {} ms, in {}", now.saturating_sub(u128::from(t - 1)), native_name(n - 1)),
            };
            let chain = CHAIN.lock().map(|c| c.clone()).unwrap_or_default();
            tracing::error!("script hook: the title's frame number has stood at {frame} for {} ms; {inside}; the tick's title chain {chain}", now - same_since);
            for line in jaxe_linux::wait::standing(std::time::Duration::from_millis((now - same_since) as u64)) {
                tracing::error!("script hook: standing wait: {line}");
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("script hook: no watch thread: {e}");
    }
}

pub(crate) fn chain() -> String {
    CHAIN.lock().map(|c| c.clone()).unwrap_or_default()
}

#[repr(C)]
pub(crate) struct Context {
    pub(crate) args: *mut u64,
    pub(crate) ret: *mut u64,
    pub(crate) argc: i32,
    pub(crate) retc: u32,
}

#[repr(C, align(16))]
pub(crate) struct Cells(pub(crate) [u64; 16]);

pub(crate) struct Natives<'a>(&'a Hook, usize);

impl Natives<'_> {
    pub(crate) fn script_thread(&self) -> usize {
        self.1
    }
    pub(crate) fn title_base(&self) -> usize {
        self.0.base
    }
    pub(crate) fn call(&self, native: Native, args: &mut Cells, argc: usize, retc: usize) -> Cells {
        let mut ret = Cells([0; 16]);
        assert!(argc <= args.0.len() && retc <= ret.0.len());
        let mut handler = self.0.handlers[native as usize];
        if handler == 0 && native == Native::CreateVehicle {
            handler = crate::mods::natives::handler_for_hash(0xE964_9529_58DE_F7B3).unwrap_or(0);
        }
        assert_ne!(handler, 0, "unbound native {native:?}");
        let mut context = Context {
            args: args.0.as_mut_ptr(),
            ret: if retc == 0 {
                std::ptr::null_mut()
            } else {
                ret.0.as_mut_ptr()
            },
            argc: argc as i32,
            retc: retc as u32,
        };
        // SAFETY: a handler found by its id at install, of the shape `fn(context*)`; the cells
        // are what its body reads (each caller in `route/tour.rs` says which).
        let f: extern "win64" fn(*mut Context) = unsafe { std::mem::transmute(handler) };
        NATIVE_US.store(process_us() as u64, Ordering::Relaxed);
        IN_NATIVE.store(native as usize + 1, Ordering::Release);
        f(&mut context);
        IN_NATIVE.store(0, Ordering::Relaxed);
        ret
    }
}

extern "win64" fn script_tick(thread: usize) {
    let Some(hook) = HOOK.get() else { return };
    if BUSY.swap(true, Ordering::Acquire) {
        return;
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tick(hook, thread)));
    match result {
        Ok(exit) => {
            BUSY.store(false, Ordering::Release);
            if let Some(exit) = exit {
                exit.request();
            }
        }
        Err(_) => {
            crate::route::flight::disarm();
            tracing::error!("script hook: the tick panicked; no more ticks");
            hook.stub.hold();
            BUSY.store(false, Ordering::Release);
        }
    }
}

/// Whether the title finds the script whose thread is current. While a save loads it may not, and
/// natives that need that script, as `GET_HASH_OF_THIS_SCRIPT_NAME`, then read through null.
///
/// # Safety
///
/// `this_script` must be [`THIS_SCRIPT`] in the mapped title, or a function of its shape, callable
/// on this thread.
unsafe fn script_is_found(this_script: usize) -> bool {
    let mut id = 0u32;
    // SAFETY: the caller's promise; it writes one `u32`.
    unsafe {
        let this_script: extern "win64" fn(*mut u32) = std::mem::transmute(this_script);
        this_script(&mut id);
    }
    id != 0
}

static CHAIN: jaxe_probe::Mutex<String> = jaxe_probe::Mutex::new(String::new());

fn title_chain(_base: usize, _size: usize, _depth: usize) -> Vec<u32> {
    Vec::new()
}

struct ScriptContext {
    current: *mut usize,
    was: usize,
    id: *mut u32,
    id_was: u32,
}
impl Drop for ScriptContext {
    fn drop(&mut self) {
        TICK_SINCE.store(0, Ordering::Relaxed);
        TICK_ENDED.store(process_us() as u64 + 1, Ordering::Relaxed);
        // SAFETY: pointers into this same call's live title TLS.
        unsafe {
            self.id.write(self.id_was);
            self.current.write(self.was);
        }
    }
}

pub const MOD_ELECT_FRAMES: u32 = 60;
pub const MOD_LOST_FRAMES: u32 = 90;

/// Single-thread election for `mods::tick`, mirroring `route::downtown`'s election rules:
/// observe candidate script threads for [`MOD_ELECT_FRAMES`] frames to pick the most consistent
/// thread, stick to it across frames, and fail over to a fresh election if it goes idle for
/// [`MOD_LOST_FRAMES`] frames.
#[derive(Debug, Default)]
pub struct ModThreadElection {
    chosen: Option<(u32, u32)>,
    election: Option<(u32, Vec<(u32, u32, u32)>)>,
}

impl ModThreadElection {
    pub const fn new() -> Self {
        Self {
            chosen: None,
            election: None,
        }
    }

    pub fn elected(&self) -> Option<u32> {
        self.chosen.map(|(id, _)| id)
    }

    /// Observes `thread_id` running on `frame`. Returns `true` iff `thread_id` is the elected
    /// script thread that owns mod ticking.
    pub fn observe(&mut self, frame: u32, thread_id: u32) -> bool {
        if let Some((chosen_id, last_seen)) = self.chosen {
            if thread_id == chosen_id {
                self.chosen = Some((chosen_id, frame));
                return true;
            }
            if frame.wrapping_sub(last_seen) < MOD_LOST_FRAMES {
                return false;
            }
            tracing::info!(
                thread = chosen_id,
                frame,
                last_seen,
                "script hook: elected mod script thread went idle; electing another"
            );
            self.chosen = None;
        }
        let (start, seen) = self.election.get_or_insert_with(|| (frame, Vec::new()));
        match seen.iter_mut().find(|entry| entry.0 == thread_id) {
            Some(entry) if entry.2 != frame => {
                entry.1 += 1;
                entry.2 = frame;
            }
            Some(_) => {}
            None => seen.push((thread_id, 1, frame)),
        }
        if frame.wrapping_sub(*start) < MOD_ELECT_FRAMES {
            return false;
        }
        let best = seen
            .iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map(|entry| (entry.0, entry.1));
        let span = frame.wrapping_sub(*start);
        let candidates = seen.len();
        self.election = None;
        let Some((winner, frames)) = best else {
            return false;
        };
        self.chosen = Some((winner, frame));
        tracing::info!(
            thread = winner,
            frames,
            of = span,
            candidates,
            "script hook: elected mod script thread"
        );
        winner == thread_id
    }
}

static MOD_ELECTION: jaxe_probe::Mutex<ModThreadElection> =
    jaxe_probe::Mutex::new(ModThreadElection::new());

thread_local! {
    static CURRENT_SCRIPT_THREAD: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn current_script_thread() -> usize {
    CURRENT_SCRIPT_THREAD.get()
}

enum ModVehicleSpawn {
    Looking {
        model_key: u64,
        at: [f32; 3],
        heading: f32,
        since: std::time::Instant,
        checked: std::collections::HashSet<u64>,
        probes: usize,
        last_error: Option<crate::route::downtown::RouteError>,
    },
    Creating {
        task: crate::route::downtown::Spawning,
        thread: usize,
        since: std::time::Instant,
    },
}

static MOD_VEHICLE_SPAWN: jaxe_probe::Mutex<Option<ModVehicleSpawn>> =
    jaxe_probe::Mutex::new(None);
static MOD_VEHICLE_SPAWN_ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn queue_mod_vehicle_spawn(model_key: u64, at: [f32; 3], heading: f32) {
    let mut slot = MOD_VEHICLE_SPAWN.lock().unwrap_or_else(|e| e.into_inner());
    *slot = Some(ModVehicleSpawn::Looking {
        model_key,
        at,
        heading,
        since: std::time::Instant::now(),
        checked: std::collections::HashSet::new(),
        probes: 0,
        last_error: None,
    });
    MOD_VEHICLE_SPAWN_ACTIVE.store(true, Ordering::Release);
}

pub(crate) fn clear_mod_vehicle_spawn() {
    MOD_VEHICLE_SPAWN_ACTIVE.store(false, Ordering::Release);
    *MOD_VEHICLE_SPAWN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn poll_mod_vehicle_spawn(ped_exists: bool, n: &Natives<'_>) -> bool {
    if !MOD_VEHICLE_SPAWN_ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    if !ped_exists {
        return false;
    }
    let spawn = {
        let mut slot = MOD_VEHICLE_SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        slot.take()
    };
    let Some(spawn) = spawn else {
        MOD_VEHICLE_SPAWN_ACTIVE.store(false, Ordering::Release);
        return false;
    };
    let next = match spawn {
        ModVehicleSpawn::Looking {
            model_key,
            at,
            heading,
            since,
            mut checked,
            mut probes,
            mut last_error,
        } => {
            if since.elapsed() >= std::time::Duration::from_secs(30) {
                tracing::warn!(
                    model_key = format_args!("{model_key:#x}"),
                    probes,
                    ?last_error,
                    "mods: vehicle script search timed out"
                );
                crate::mods::emit_host_event(
                    "jaxe:spawn_vehicle_result",
                    b"err:No active vehicle script",
                );
                None
            } else if n.0.handlers[Native::CreateVehicle as usize] == 0
                && crate::mods::natives::handler_for_hash(0xE964_9529_58DE_F7B3).is_none()
            {
                crate::mods::emit_host_event(
                    "jaxe:spawn_vehicle_result",
                    b"err:CreateVehicle native unavailable",
                );
                None
            } else {
                let candidate = match crate::route::downtown::current_program(n) {
                    Ok(program) if checked.insert(program) => {
                        probes += 1;
                        match crate::route::downtown::vehicle_task_token(program) {
                            Ok(token) => Some((program, token)),
                            Err(why) => {
                                last_error = Some(why);
                                None
                            }
                        }
                    }
                    Ok(_) => None,
                    Err(why) => {
                        last_error = Some(why);
                        None
                    }
                };
                if let Some((program, token)) = candidate {
                    tracing::info!(
                        model_key = format_args!("{model_key:#x}"),
                        program = format_args!("{program:#x}"),
                        token,
                        "mods: creating vehicle"
                    );
                    match crate::route::downtown::spawn_vehicle(n, model_key, at, heading, token) {
                        Ok(task) => Some(ModVehicleSpawn::Creating {
                            task,
                            thread: n.script_thread(),
                            since,
                        }),
                        Err(why) => {
                            let msg = format!("err:{why}");
                            crate::mods::emit_host_event(
                                "jaxe:spawn_vehicle_result",
                                msg.as_bytes(),
                            );
                            None
                        }
                    }
                } else {
                    Some(ModVehicleSpawn::Looking {
                        model_key,
                        at,
                        heading,
                        since,
                        checked,
                        probes,
                        last_error,
                    })
                }
            }
        }
        ModVehicleSpawn::Creating {
            mut task,
            thread,
            since,
        } => {
            if n.script_thread() == thread {
                match task.poll(n) {
                    Ok(Some(_)) => {
                        crate::mods::emit_host_event("jaxe:spawn_vehicle_result", b"ok");
                        None
                    }
                    Err(why) => {
                        let msg = format!("err:{why}");
                        crate::mods::emit_host_event(
                            "jaxe:spawn_vehicle_result",
                            msg.as_bytes(),
                        );
                        None
                    }
                    Ok(None) => Some(ModVehicleSpawn::Creating {
                        task,
                        thread,
                        since,
                    }),
                }
            } else if since.elapsed() < std::time::Duration::from_secs(60) {
                Some(ModVehicleSpawn::Creating {
                    task,
                    thread,
                    since,
                })
            } else {
                crate::mods::emit_host_event(
                    "jaxe:spawn_vehicle_result",
                    b"err:Vehicle script ended before confirmation",
                );
                None
            }
        }
    };
    let active = next.is_some();
    if let Some(next) = next {
        let mut slot = MOD_VEHICLE_SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(next);
        }
        MOD_VEHICLE_SPAWN_ACTIVE.store(true, Ordering::Release);
    } else {
        let slot = MOD_VEHICLE_SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        MOD_VEHICLE_SPAWN_ACTIVE.store(slot.is_some(), Ordering::Release);
    }
    active
}

pub(crate) fn with_current_script_thread<R>(thread: usize, run: impl FnOnce() -> R) -> R {
    struct Guard(usize);
    impl Drop for Guard {
        fn drop(&mut self) {
            CURRENT_SCRIPT_THREAD.set(self.0);
        }
    }
    let _guard = Guard(CURRENT_SCRIPT_THREAD.replace(thread));
    run()
}

fn camera_control(n: &Natives<'_>, ped: bool) -> rico::turn::CameraControl {
    use rico::turn::CameraControl;

    if !ped {
        return CameraControl::Player;
    }
    let flag = |native, args: &[u64]| n.call(native, &mut crate::route::cells(args), args.len(), 1).0[0] & 0xff != 0;
    if crate::vehicle_seat::holding_pressure_washer() || flag(Native::IsCutscenePlaying, &[]) {
        return CameraControl::Scripted;
    }
    let aiming = rico::turn::aiming_now();
    let gameplay = flag(Native::IsGameplayCamRendering, &[]);
    if !gameplay && !aiming {
        CameraControl::Scripted
    } else if gameplay && aiming && flag(Native::IsPlayerInteractiveFocusing, &[0]) {
        CameraControl::Interactive
    } else {
        CameraControl::Player
    }
}

fn tick(hook: &Hook, thread: usize) -> Option<crate::route::flight::BenchmarkExit> {
    // SAFETY: reads of the title's globals (in `.data`) and of this thread's block.
    unsafe {
        let frame = ((hook.base + FRAME_NUMBER) as *const u32).read_volatile();
        let block = jaxe_loader::title_tls_block()?;
        let current = (block + TLS_SCRIPT_THREAD) as *mut usize;
        let was = current.read();
        // Not from recursive interpreter calls.
        let eligible = thread != 0
            && ((block + TLS_VM_READY) as *const u8).read() != 0
            && was == thread
            && ((thread + THREAD_CALLS) as *const u32).read() == 1;
        if !eligible {
            let skipped = SKIPPED.fetch_add(1, Ordering::Relaxed) + 1;
            if skipped == 100_000 && TICKED.load(Ordering::Relaxed) == 0 {
                tracing::warn!("script hook: {skipped} calls on new frames and none outermost yet");
            }
            return None;
        }
        if TICKED.fetch_add(1, Ordering::Relaxed) == 0 {
            tracing::info!(
                "script hook: first tick, title frame {frame}, after {} calls passed by",
                SKIPPED.load(Ordering::Relaxed)
            );
        }
        let instance = ((thread + THREAD_INSTANCE) as *const usize).read();
        if instance == 0 {
            return None;
        }
        let thread_id = ((instance + INSTANCE_ID) as *const u32).read();
        let ped = ((hook.base + PLAYER_PED) as *const usize).read_volatile();
        if hook.downtown && ped == 0 {
            hook.stub.last_frame().store(frame, Ordering::Relaxed);
            return None;
        }
        let id = (block + TLS_SCRIPT_ID) as *mut u32;
        let id_was = id.read();
        TICK_TID.store(jaxe_linux::thread::tid(), Ordering::Relaxed);
        let _scope = ScriptContext {
            current,
            was,
            id,
            id_was,
        };
        let natives = Natives(hook, thread);
        if hook.downtown
            && (id_was != thread_id || !crate::route::downtown::owns_tick(&natives, frame, thread_id))
        {
            if crate::route::downtown::finished() && !crate::mods::ticking() {
                hook.stub.hold();
            }
            return None;
        }
        TICK_SINCE.store(process_ms() as u64 + 1, Ordering::Relaxed);
        static WORLD_FRAME: AtomicU32 = AtomicU32::new(u32::MAX);
        static MOD_TICK_FRAME: AtomicU32 = AtomicU32::new(u32::MAX);
        let tick_world = WORLD_FRAME.swap(frame, Ordering::Relaxed) != frame;
        let mods_ticking = crate::mods::ticking();
        let mod_owns = if hook.downtown {
            tick_world
        } else if mods_ticking {
            MOD_ELECTION
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .observe(frame, thread_id)
        } else {
            false
        };
        let mut observer_wants_more = false;
        if mods_ticking {
            let mark = ScriptLockMark::take();
            with_current_script_thread(thread, || {
                observer_wants_more = crate::mods::notify_script_observers(thread, frame);
                if mod_owns && MOD_TICK_FRAME.swap(frame, Ordering::Relaxed) != frame {
                    crate::mods::tick(frame, ped != 0);
                }
            });
            if let Some(mark) = mark {
                let released = mark.restore();
                if released > 0 {
                    let times = TICKS_LEFT_LOCKED.fetch_add(1, Ordering::Relaxed) + 1;
                    if times <= 8 || times.is_power_of_two() {
                        tracing::warn!(
                            released,
                            before = mark.depth,
                            times,
                            "script hook: restored script lock levels the mods' tick left held"
                        );
                    }
                }
            }
        }
        let mod_spawn_active = poll_mod_vehicle_spawn(ped != 0, &natives);
        // The first script of the frame may have no current script id. Leave the frame open
        // for a later script while a seat read is due, without repeating the world tick.
        let seat_due = hook.seat && crate::vehicle_seat::due(frame);
        let seat_ready = seat_due && script_is_found(hook.base + THIS_SCRIPT);
        let keep_unlatched = observer_wants_more || mod_spawn_active || (seat_due && !seat_ready);
        let mod_done = !mods_ticking || mod_owns || MOD_TICK_FRAME.load(Ordering::Relaxed) == frame;
        if !hook.flight && !keep_unlatched && mod_done {
            hook.stub.last_frame().store(frame, Ordering::Relaxed);
        }
        if tick_world && !hook.downtown && crate::route::tour::wants_chain() {
            let chain: Vec<String> = title_chain(hook.base, hook.size, 10)
                .iter()
                .map(|r| format!("+{r:#x}"))
                .collect();
            if let Ok(mut c) = CHAIN.lock() {
                *c = chain.join("<");
            }
        }
        if tick_world && hook.seat && rico::enabled() {
            let control = camera_control(&natives, ped != 0);
            rico::turn::set_camera_control(frame, control);
            if jaxe_win32::look::enabled() {
                let player = (ped != 0 && control == rico::turn::CameraControl::Player).then(|| {
                    let handle = crate::route::call(&natives, Native::PlayerPedId, &[], 2);
                    crate::route::located(&natives, handle, true)
                });
                jaxe_win32::look::player(player);
            }
        }
        if hook.camera && (!mods_ticking || tick_world) {
            *CAMERA.lock().unwrap_or_else(|e| e.into_inner()) = rendered_camera(&natives);
        }
        if hook.downtown {
            crate::route::downtown::tick(&natives);
            if crate::route::downtown::finished() && !crate::mods::ticking() {
                hook.stub.hold();
            }
        } else {
            if hook.flight {
                let (active, exit) = crate::route::flight::tick(frame, ped != 0, &natives, tick_world);
                if tick_world
                    && ped != 0
                    && exit.is_none()
                    && let Some(probe) = &hook.probe
                    && let Ok(mut probe) = probe.try_lock()
                {
                    probe.tick(frame, &natives);
                }
                if active || (!keep_unlatched && mod_done) {
                    hook.stub.last_frame().store(frame, Ordering::Relaxed);
                }
                if active {
                    return exit;
                }
            }
            if tick_world {
                crate::route::tour::tick(frame, ped != 0, &natives);
                crate::route::scene::tick(frame, ped != 0, &natives);
            }
            if seat_ready {
                crate::vehicle_seat::tick(frame, ped != 0, &natives);
            }
        }
    }
    None
}

pub use crate::route::flight::{
    BENCHMARK_CLOCK, BENCHMARK_INVINCIBLE, BENCHMARK_MAX_WANTED_LEVEL, BENCHMARK_WEATHER,
    BenchmarkFlightEvent, BenchmarkFlightHooks, BenchmarkRunOutcome, BenchmarkSegment,
    BenchmarkSessionEvent, BenchmarkSessionHooks, benchmark_controls_player, benchmark_curtain_active,
    benchmark_menu_accept, benchmark_route_hash, benchmark_title_build_id, builtin_benchmark_route_hash,
    install_benchmark_flight_hooks, install_benchmark_present_id_reader, install_benchmark_session_hooks,
};

#[derive(Debug, Clone)]
pub struct Script {
    pub route: crate::route::Route<std::convert::Infallible>,
    pub benchmark_flight: bool,
    pub spin: u32,
    pub look_down: u32,
    pub spin_stick: crate::route::SpinStick,
    pub aim: crate::route::Aim,
    pub weapon_wheel: Option<crate::route::Wheel>,
    pub clock: Option<crate::route::Clock>,
    /// The folder a scene's shots are written to.
    pub shots: std::path::PathBuf,
}

/// The title's rendered camera as of the last tick: position, up, right, forward, in world metres (z up).
static CAMERA: std::sync::Mutex<Option<[[f32; 3]; 4]>> = std::sync::Mutex::new(None);

/// The title's rendered camera as of the last script tick (position, up, right, forward), for frame
/// generation; `None` before the first tick, or without `display.frame_generation` or the hook.
pub fn camera() -> Option<[[f32; 3]; 4]> {
    *CAMERA.lock().unwrap_or_else(|e| e.into_inner())
}

/// The rendered camera: its coordinates, and its rotation in rotation order 2 (pitch, roll, heading; radians, as
/// SET_CAM_ROT takes them in this title), turned into its axes. `None` when a value is not finite.
pub(crate) fn rendered_camera(n: &Natives<'_>) -> Option<[[f32; 3]; 4]> {
    let v3 = |c: Cells| {
        [f32::from_bits(c.0[0] as u32), f32::from_bits((c.0[0] >> 32) as u32), f32::from_bits(c.0[1] as u32)]
    };
    let at = v3(n.call(Native::GetFinalRenderedCamCoord, &mut crate::route::tour::cells(&[]), 0, 2));
    let rot = v3(n.call(Native::GetFinalRenderedCamRot, &mut crate::route::tour::cells(&[2]), 1, 2));
    once_rot(rot);
    let [up, right, forward] = axes(rot);
    let camera = [at, up, right, forward];
    camera.as_flattened().iter().all(|v| v.is_finite()).then_some(camera)
}

fn once_rot(rot: [f32; 3]) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::info!(?rot, "frame generation: the title's first rendered camera rotation")
    });
}

/// Up, right and forward of a camera turned by (pitch, roll, heading) in rotation order 2: heading about z, then
/// pitch about x, then roll about y, applied to the camera's own right x, forward y and up z.
fn axes([pitch, roll, heading]: [f32; 3]) -> [[f32; 3]; 3] {
    let ((sp, cp), (sr, cr), (sh, ch)) = (pitch.sin_cos(), roll.sin_cos(), heading.sin_cos());
    let forward = [-sh * cp, ch * cp, sp];
    let right = [ch * cr - sh * sp * sr, sh * cr + ch * sp * sr, -cp * sr];
    let up = [ch * sr + sh * sp * cr, sh * sr - ch * sp * cr, cp * cr];
    [up, right, forward]
}

/// # Safety
/// `image` is the title, mapped, its imports bound, and no title thread runs yet.
pub unsafe fn install_asked(base: usize, info: &jaxe_pe::ImageInfo, sample: fn() -> u64) {
    let settings = crate::settings::settings();
    let script = settings.script.as_ref();
    let probe = geometry_probe::asked(settings, info);
    let downtown = crate::route::downtown::requested();
    crate::route::flight::configure_benchmark_probe(sample);
    let flight = (!downtown).then(crate::route::flight::asked).flatten();
    let benchmark_flight = script.is_some_and(|s| s.benchmark_flight);
    if benchmark_flight && flight.is_none() {
        crate::route::flight::abort_setup();
        return;
    }
    let tour = (!downtown && flight.is_none())
        .then(crate::route::tour::Switches::asked)
        .flatten();
    let scene = (!downtown && flight.is_none())
        .then(crate::route::scene::asked)
        .flatten();
    let asi = !downtown && flight.is_none() && settings.asi.is_some();
    if settings.discord && !downtown && flight.is_none() {
        crate::presence::start();
    }
    // Keyboard and mouse read the player's seat (`vehicle_seat.rs`).
    let seat = !downtown && flight.is_none() && rico::enabled();
    let camera = settings.frame_generation;
    if !downtown && flight.is_none() && tour.is_none() && scene.is_none() && !seat && !asi && !camera {
        return;
    }
    let route_startup = scene.as_ref().is_some_and(|s| s.places_player)
        || tour.as_ref().is_some_and(|sw| sw.fixed_pan(0));
    // SAFETY: the caller's promise.
    let installed = unsafe {
        install(base, info, Modes { downtown, route_startup, seat, flight: flight.is_some(), camera }, probe)
    };
    match installed {
        Ok(()) if downtown => crate::route::downtown::start(sample),
        Ok(()) if flight.is_some() => crate::route::flight::start(flight.expect("a flight")),
        Ok(()) => {
            if let Some(tour) = tour {
                crate::route::tour::start(tour);
            }
            if let Some(scene) = scene {
                crate::route::scene::start(scene);
            }
        }
        Err(why) => match install_loss(downtown, flight.is_some(), tour.is_some() || scene.is_some(), seat, asi) {
            InstallLoss::Flight => {
                tracing::error!("camera flight: off: script hook not installed: {why:#}");
                crate::route::lost(format_args!("script hook not installed: {why:#}"));
                if benchmark_flight {
                    crate::route::flight::abort_setup();
                }
            }
            InstallLoss::Downtown => {
                tracing::error!("bench route: off: script hook not installed: {why:#}");
                crate::route::lost(format_args!("script hook not installed: {why:#}"));
            }
            InstallLoss::Tour => {
                tracing::error!("script tour: off: script hook not installed: {why:#}");
                crate::route::lost(format_args!("script hook not installed: {why:#}"));
            }
            loss @ (InstallLoss::Seat | InstallLoss::Asi | InstallLoss::Camera) => {
                // A preloaded script extender (VISE) can hold the script entry until a mod moves it: the mods' own
                // install then takes these along (`ensure_mod_tick`).
                let _ = MISSED.set(Missed { seat, camera });
                match loss {
                    InstallLoss::Seat => {
                        tracing::error!("keyboard and mouse: the player's seat is not read: script hook not installed: {why:#}")
                    }
                    InstallLoss::Asi => tracing::error!("asi: off: script hook not installed: {why:#}"),
                    _ => tracing::warn!("frame generation: no camera for AMD: script hook not installed: {why:#}"),
                }
            }
        },
    }
}

/// What the start asked of the script hook and did not get, because the hook could not go in then.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Missed {
    seat: bool,
    camera: bool,
}

static MISSED: OnceLock<Missed> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstallLoss {
    Flight,
    Downtown,
    Tour,
    Seat,
    Asi,
    Camera,
}

/// Which failure a refused install reports, and for a flight or tour marks the run lost. A tour
/// comes before the seat reader, which can be on at the same time: a tour that lost its hook is
/// lost whatever else was asked for.
fn install_loss(downtown: bool, flight: bool, tour: bool, seat: bool, asi: bool) -> InstallLoss {
    if flight {
        InstallLoss::Flight
    } else if downtown {
        InstallLoss::Downtown
    } else if tour {
        InstallLoss::Tour
    } else if seat {
        InstallLoss::Seat
    } else if asi {
        InstallLoss::Asi
    } else {
        InstallLoss::Camera
    }
}

/// Which route features the one script-hook install arms.
struct Modes {
    downtown: bool,
    /// A route that places the player reads the loading and fade state.
    route_startup: bool,
    seat: bool,
    flight: bool,
    camera: bool,
}

unsafe fn install(
    base: usize,
    info: &jaxe_pe::ImageInfo,
    modes: Modes,
    probe: Option<Probe>,
) -> Result<()> {
    let Modes { downtown, route_startup, seat, flight, camera } = modes;
    if info.timestamp != TIMESTAMP {
        bail!(
            "the title's PE timestamp is {}, the hook knows {TIMESTAMP} (1.0.2.1) only",
            info.timestamp
        );
    }
    // The mapped header, too.
    // SAFETY: the headers are mapped.
    let mapped = unsafe {
        let nt = ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((base + nt + 8) as *const u32).read_unaligned()
    };
    if mapped != TIMESTAMP {
        bail!("the mapped header's timestamp is {mapped}, not {TIMESTAMP}");
    }
    let size = info.size_of_image as usize;
    let (site, expected) = (SCRIPT_INTERPRET, &SCRIPT_INTERPRET_HEAD);
    if [site + expected.len(), FRAME_NUMBER + 4, PLAYER_PED + 8]
        .iter()
        .any(|&end| end > size)
    {
        bail!("the image is too small for the hook's offsets");
    }
    // SAFETY: inside the mapped image.
    let head = unsafe { std::slice::from_raw_parts((base + site) as *const u8, expected.len()) };
    if head != expected {
        bail!("script entry (+{site:#x}) starts {head:02x?}, not {expected:02x?}");
    }
    let section = |name: &str| info.sections.iter().find(|s| s.name == name);
    let (Some(text), Some(pdata)) = (section(".text"), section(".pdata")) else {
        bail!("no .text or .pdata section");
    };
    let text_range = text.rva as usize..(text.rva + text.virtual_size) as usize;
    let start = std::time::Instant::now();
    // SAFETY: the image is mapped from its base to the end of `.text`.
    let bytes = unsafe { std::slice::from_raw_parts(base as *const u8, text_range.end) };
    let checking_view = crate::route::checking_view();
    let startup = downtown || flight || checking_view || route_startup;
    let player_camera = |native| seat && matches!(native, Native::IsGameplayCamRendering | Native::IsCutscenePlaying);
    let active = NATIVES
        .iter()
        .chain(&DOWNTOWN_NATIVES)
        .chain(FLIGHT_NATIVES.iter().take(if flight { FLIGHT_NATIVES.len() } else { 0 }))
        .chain(LOADING_NATIVES.iter().filter(|_| startup))
        .chain(STARTUP_NATIVES.iter().filter(|n| startup || player_camera(n.0)))
        .chain(CAMERA_NATIVES.iter().filter(|_| camera || flight || checking_view))
        .chain(&WORLD_NATIVES);
    let extra_menu = MENU_NATIVES.iter().filter(|native| {
        (seat && matches!(native.0, Native::GetEntityModel))
            || (checking_view && matches!(native.0, Native::GetHeading))
    });
    let active = active.chain(extra_menu)
        .chain(RICO_NATIVES.iter().take(if seat { RICO_NATIVES.len() } else { 0 }));
    let ids: Vec<u64> = active.clone().map(|n| n.2).collect();
    let title_functions = functions(base, pdata);
    let found = find_handlers(bytes, text_range.clone(), &title_functions, &ids);
    let mut handlers = [0; TOTAL_NATIVES];
    let mut refused = Vec::new();
    for (&(native, name, _, expected), found) in active.zip(found) {
        match found {
            Ok(at) if at == expected => handlers[native as usize] = base + at,
            Ok(at) => refused.push(format!(
                "{name} found at +{at:#x}, 1.0.2.1 has it at +{expected:#x}"
            )),
            Err(why) => refused.push(format!("{name}: {why}")),
        }
    }
    if !refused.is_empty() {
        bail!("natives not found as expected: {}", refused.join("; "));
    }
    let probe = probe.and_then(|probe| {
        if !flight || !geometry_probe::matches_candidate_build(bytes, &text_range, info) {
            tracing::warn!("geometry probe: the flight or candidate build signature did not match");
            return None;
        }
        let candidate_ids = CANDIDATES.map(|(_, _, id, _)| id);
        let found = find_handlers(bytes, text_range.clone(), &title_functions, &candidate_ids);
        if !CANDIDATES
            .iter()
            .zip(&found)
            .all(|((_, _, _, expected), found)| found.as_ref() == Ok(expected))
        {
            tracing::warn!("geometry probe: the candidate handler registrations did not match: {found:?}");
            return None;
        }
        // SAFETY: this fingerprinted image is still in startup and the title cannot enter the sites.
        if let Err(error) = unsafe { geometry_probe::install_traces(base, bytes) } {
            tracing::warn!("geometry probe: could not install candidate traces: {error:#}");
            return None;
        }
        for (native, _, _, at) in CANDIDATES {
            handlers[native as usize] = base + at;
        }
        Some(std::sync::Mutex::new(probe))
    });
    for (rva, expected) in [
        (
            crate::route::downtown::PIN,
            [
                0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38,
            ],
        ),
        (
            crate::route::downtown::UNPIN,
            [
                0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28,
            ],
        ),
    ] {
        if !text_range.contains(&rva)
            || bytes.get(rva..rva + expected.len()) != Some(&expected)
            || title_functions
                .binary_search_by_key(&(rva as u32), |&(begin, _)| begin)
                .is_err()
        {
            bail!("vehicle helper +{rva:#x} is not the expected function");
        }
    }
    if seat
        && (!text_range.contains(&THIS_SCRIPT)
            || bytes.get(THIS_SCRIPT..THIS_SCRIPT + THIS_SCRIPT_HEAD.len())
                != Some(&THIS_SCRIPT_HEAD))
    {
        bail!("the current script's id (+{THIS_SCRIPT:#x}) is not the code 1.0.2.1 has there");
    }
    let mismatch = |&(_, rva, expected): &(&str, usize, &[u8])| {
        !text_range.contains(&rva) || bytes.get(rva..rva + expected.len()) != Some(expected)
    };
    let bad_lock = SCRIPT_LOCK_SITES.into_iter().find(mismatch);
    let script_lock = bad_lock.is_none() && SCRIPT_LOCK + 32 <= size;
    if flight {
        let mut sites = crate::route::flight::SITES.into_iter().chain(crate::route::lap::SITES);
        if let Some((name, rva, _)) = bad_lock.or_else(|| sites.find(mismatch)) {
            bail!("camera flight: {name} (+{rva:#x}) is not the code 1.0.2.1 has there");
        }
        if !script_lock {
            bail!("camera flight: script lock (+{SCRIPT_LOCK:#x}) outside the title image");
        }
        // SAFETY: the caller's promise; StopRendering's bytes were compared just above.
        unsafe { crate::route::flight::install_guard(base) }
            .map_err(|e| anyhow::anyhow!("camera flight: the guard on StopRendering: {e}"))?;
        // SAFETY: the caller's promise; the setter's bytes were compared just above.
        unsafe { crate::route::lap::install(base) }
            .map_err(|e| anyhow::anyhow!("benchmark lap: the frame boundary: {e}"))?;
    }
    tracing::info!(
        "script hook: {} natives found by their ids in {} ms",
        ids.len(),
        start.elapsed().as_millis()
    );
    let tick = script_tick as extern "win64" fn(usize) as usize;
    // SAFETY: the exact moved prologue was compared above; the frame number is in `.data`.
    let stub =
        unsafe { Stub::build_with_head(base + site, base + FRAME_NUMBER, tick, expected.len())? };
    let at = stub.entry();
    let hook = HOOK.get_or_init(|| Hook {
        base,
        size,
        script_lock,
        stub,
        handlers,
        downtown,
        seat,
        flight,
        camera,
        probe,
    });
    // SAFETY: no title thread runs yet (the caller's promise).
    unsafe { hook.stub.patch()? };
    tracing::info!("script hook: installed at title+{site:#x} (stub at {at:#x})");
    watch(base);
    Ok(())
}

/// The hook that is in, or one for mods alone.
///
/// # Safety
/// The title image is mapped and no title thread has started.
pub(crate) unsafe fn ensure_mod_tick(base: usize, info: &jaxe_pe::ImageInfo) -> Result<()> {
    if HOOK.get().is_some() {
        return Ok(());
    }
    let modes = |Missed { seat, camera }| Modes { downtown: false, route_startup: false, seat, flight: false, camera };
    let missed = MISSED.get().copied().unwrap_or_default();
    if missed != Missed::default() {
        // SAFETY: caller's contract.
        match unsafe { install(base, info, modes(missed), None) } {
            Ok(()) => {
                tracing::info!(
                    seat = missed.seat,
                    camera = missed.camera,
                    "script hook: in with the mods; what was off for want of it at the start works after all"
                );
                return Ok(());
            }
            // The hook itself was made and could not be written: a second try would find it made and do no better.
            Err(why) if HOOK.get().is_some() => return Err(why),
            Err(why) => tracing::warn!("script hook: not with the player's seat and camera, trying for the mods alone: {why:#}"),
        }
    }
    // SAFETY: caller's contract.
    unsafe { install(base, info, modes(Missed::default()), None) }
}

pub(crate) fn known_natives() -> impl Iterator<Item = (&'static str, u64, usize)> {
    NATIVES
        .iter()
        .chain(&DOWNTOWN_NATIVES)
        .chain(&MENU_NATIVES)
        .chain(&FLIGHT_NATIVES)
        .chain(&LOADING_NATIVES)
        .chain(&STARTUP_NATIVES)
        .chain(&CAMERA_NATIVES)
        .chain(&RICO_NATIVES)
        .map(|&(_, name, hash, rva)| (name, hash, rva))
        .chain([
            ("GET_PLAYER_INDEX", 0x26A8_372B_B81C_7A4F, 0x450_1320),
            ("IS_PLAYER_CONTROL_ON", 0xBF30_72E0_CFFA_E89E, 0x450_3000),
        ])
}

/// Faults allowed on the same native hash before it is automatically quarantined.
pub const NATIVE_FAULT_CUTOFF: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeFault {
    /// The native handler raised a synchronous fault signal (`SIGSEGV`/`SIGBUS`/`SIGILL`/`SIGFPE`).
    Signal(u32),
    /// The native hash reached [`NATIVE_FAULT_CUTOFF`] faults and is quarantined for the session.
    Quarantined,
}

/// Tracks per-native fault counts and quarantines hashes that repeatedly fault.
#[derive(Default)]
pub struct NativeFaultTracker {
    counts: std::sync::Mutex<std::collections::HashMap<u64, u32>>,
}

impl NativeFaultTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fault_count(&self, hash: u64) -> u32 {
        self.counts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hash)
            .copied()
            .unwrap_or(0)
    }

    pub fn is_quarantined(&self, hash: u64) -> bool {
        hash != 0 && self.fault_count(hash) >= NATIVE_FAULT_CUTOFF
    }

    /// Records a fault on `hash`, returning `(new_count, newly_quarantined)`.
    pub fn record_fault(&self, hash: u64) -> (u32, bool) {
        if hash == 0 {
            return (0, false);
        }
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        let entry = counts.entry(hash).or_insert(0);
        *entry = entry.saturating_add(1);
        let count = *entry;
        (count, count == NATIVE_FAULT_CUTOFF)
    }
}

static NATIVE_FAULTS: OnceLock<NativeFaultTracker> = OnceLock::new();

fn native_faults() -> &'static NativeFaultTracker {
    NATIVE_FAULTS.get_or_init(NativeFaultTracker::new)
}

pub fn is_native_quarantined(hash: u64) -> bool {
    native_faults().is_quarantined(hash)
}

pub(crate) const LOCK_ENTER: usize = 0x4b40;
pub(crate) const LOCK_LEAVE: usize = 0x4d9_dab0;
pub(crate) const SCRIPT_LOCK: usize = 0xaad_44e0;
const THREAD_LOCK_ID: usize = 0x1454;
const LOCK_DEPTH: usize = 0x10;
const SCRIPT_LOCK_SITES: [(&str, usize, &[u8]); 3] = [
    (
        "Lock_Enter",
        LOCK_ENTER,
        &[
            0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69,
            0x1c, 0x48, 0x8b, 0x19, 0x65, 0x48, 0x8b, 0x04, 0x25, 0x58,
        ],
    ),
    (
        "Lock_Leave",
        LOCK_LEAVE,
        &[
            0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0x00, 0x00, 0x00, 0x00,
            0xff, 0xff, 0xff, 0xff, 0x44, 0x8d, 0x48, 0xff, 0x48, 0x89,
        ],
    ),
    (
        "the script lock's lea in SET_CAM_ACTIVE",
        0x3cd_64af,
        &[0x48, 0x8d, 0x3d, 0x2a, 0xe0, 0xdf, 0x06],
    ),
];

struct ScriptLock {
    base: usize,
    tls: usize,
}

impl ScriptLock {
    fn current() -> Option<Self> {
        let hook = HOOK.get().filter(|hook| hook.script_lock)?;
        let tls = jaxe_loader::title_read::title_tls_block();
        (tls != 0).then_some(Self { base: hook.base, tls })
    }

    fn depth(&self) -> u32 {
        let lock = self.base + SCRIPT_LOCK;
        let id = unsafe { ((self.tls + THREAD_LOCK_ID) as *const u32).read() };
        let state = unsafe { AtomicUsize::from_ptr(lock as *mut usize) }.load(Ordering::Acquire);
        if id == u32::MAX || (state >> 32) as u32 != id {
            return 0;
        }
        unsafe { ((lock + LOCK_DEPTH) as *const u32).read() }
    }

    fn restore(&self, before: u32) -> u32 {
        let held = self.depth().saturating_sub(before);
        let args = [(self.base + SCRIPT_LOCK) as u64, 0, 0, 0, 0, 0, 0, 0];
        for done in 0..held {
            if let Err(fault) = unsafe { crate::mods::guard::call_title(self.base + LOCK_LEAVE, &args) } {
                tracing::error!(signal = fault.sig, done, before, "script hook: failed to restore the script lock");
                return done;
            }
        }
        held
    }
}

static TICKS_LEFT_LOCKED: AtomicU32 = AtomicU32::new(0);

pub(crate) struct ScriptLockMark {
    lock: ScriptLock,
    depth: u32,
}

impl ScriptLockMark {
    pub(crate) fn take() -> Option<Self> {
        let lock = ScriptLock::current()?;
        let depth = lock.depth();
        Some(Self { lock, depth })
    }

    pub(crate) fn restore(&self) -> u32 {
        self.lock.restore(self.depth)
    }
}

unsafe fn invoke_native_16_guarded(
    address: usize,
    arguments: &[u64],
) -> std::result::Result<[u64; 16], jaxe_loader::title_read::GuardedFault> {
    #[repr(align(32))]
    struct Scratch<const N: usize>([u64; N]);
    let mut args = Scratch([0; 32]);
    args.0[..arguments.len()].copy_from_slice(arguments);
    // Some handlers write full vector or structure results past the four ABI cells.
    let mut ret = Scratch([0; 16]);
    let mut context = Context {
        args: args.0.as_mut_ptr(),
        ret: ret.0.as_mut_ptr(),
        argc: arguments.len() as i32,
        retc: 4,
    };
    let call_args = [&raw mut context as u64, 0, 0, 0, 0, 0, 0, 0];
    // SAFETY: caller guarantees `address` is a verified Win64 native handler taking `*mut Context`
    // in `rcx`; `call_title_guarded` recovers from synchronous hardware faults cleanly.
    unsafe { call_title_guarded(address, &call_args) }?;
    Ok(ret.0)
}

pub(crate) unsafe fn call_title_guarded(
    address: usize,
    args: &[u64; 8],
) -> std::result::Result<u64, jaxe_loader::title_read::GuardedFault> {
    let mark = ScriptLockMark::take();
    let returned = unsafe { crate::mods::guard::call_title(address, args) };
    if returned.is_err()
        && let Some(mark) = mark
    {
        let released = mark.restore();
        if released > 0 {
            tracing::warn!(
                released,
                before = mark.depth,
                called = format_args!("+{:#x}", address.wrapping_sub(mark.lock.base)),
                "script hook: restored script lock after a fault in a title function"
            );
        }
    }
    returned
}

unsafe fn mod_call_16_guarded_with(
    tracker: &NativeFaultTracker,
    hash: u64,
    address: usize,
    arguments: &[u64],
) -> std::result::Result<[u64; 16], NativeFault> {
    if tracker.is_quarantined(hash) {
        return Err(NativeFault::Quarantined);
    }
    // SAFETY: forwarded under caller's contract.
    match unsafe { invoke_native_16_guarded(address, arguments) } {
        Ok(ret) => Ok(ret),
        Err(fault) => {
            let (count, newly_quarantined) = tracker.record_fault(hash);
            // Where it faulted, and what was at the address it touched.
            let at = jaxe_loader::crash::locate(fault.rip as usize);
            let touched = format!("{:#x} ({})", fault.addr, jaxe_loader::crash::memory_at(fault.addr as usize));
            if newly_quarantined {
                tracing::error!(
                    hash = format_args!("{hash:#018x}"),
                    sig = fault.sig,
                    at,
                    touched,
                    faults = count,
                    "script hook: native quarantined after repeated faults"
                );
            } else {
                tracing::warn!(
                    hash = format_args!("{hash:#018x}"),
                    sig = fault.sig,
                    at,
                    touched,
                    faults = count,
                    "script hook: native call faulted and was recovered"
                );
            }
            Err(NativeFault::Signal(fault.sig))
        }
    }
}

/// Fault-guarded 16-cell native call with per-hash quarantine after [`NATIVE_FAULT_CUTOFF`] faults.
///
/// # Safety
/// `address` is a verified native handler matching `arguments`, invoked with a live script context.
pub unsafe fn mod_call_16_guarded(
    hash: u64,
    address: usize,
    arguments: &[u64],
) -> std::result::Result<[u64; 16], NativeFault> {
    // SAFETY: forwarded under the caller's contract against the session fault tracker.
    unsafe { mod_call_16_guarded_with(native_faults(), hash, address, arguments) }
}

/// Fault-guarded 4-cell native call with per-hash quarantine after [`NATIVE_FAULT_CUTOFF`] faults.
///
/// # Safety
/// `address` is a verified native handler matching `arguments`, invoked with a live script context.
pub unsafe fn mod_call_guarded(
    hash: u64,
    address: usize,
    arguments: &[u64],
) -> std::result::Result<[u64; 4], NativeFault> {
    // SAFETY: forwarded under the caller's contract.
    let ret = unsafe { mod_call_16_guarded(hash, address, arguments)? };
    Ok(std::array::from_fn(|i| ret[i]))
}

#[cfg(test)]
pub(crate) unsafe fn mod_call_16(address: usize, arguments: &[u64]) -> [u64; 16] {
    // SAFETY: forwarded under the caller's contract with fault recovery.
    match unsafe { invoke_native_16_guarded(address, arguments) } {
        Ok(ret) => ret,
        Err(fault) => {
            tracing::warn!(
                address = format_args!("{address:#x}"),
                sig = fault.sig,
                "script hook: mod_call_16 faulted and was recovered"
            );
            [0; 16]
        }
    }
}

#[cfg(test)]
pub(crate) unsafe fn mod_call(address: usize, arguments: &[u64]) -> [u64; 4] {
    // SAFETY: forwarded under the caller's contract.
    let ret = unsafe { mod_call_16(address, arguments) };
    std::array::from_fn(|i| ret[i])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::arch::x86_64::{__m128i, _mm_set_epi64x, _mm_storeu_si128};

    /// Each native is called at the handler the 1.0.2.1 catalog lists for its id: a wrong id or offset refuses
    /// every route at startup.
    #[test]
    fn every_native_sits_where_the_catalog_puts_its_id() {
        for (_, name, id, at) in NATIVES
            .iter()
            .chain(&DOWNTOWN_NATIVES)
            .chain(&MENU_NATIVES)
            .chain(&FLIGHT_NATIVES)
            .chain(&LOADING_NATIVES)
            .chain(&STARTUP_NATIVES)
            .chain(&CAMERA_NATIVES)
            .chain(&WORLD_NATIVES)
            .chain(&RICO_NATIVES)
        {
            let listed = crate::native_catalog::NATIVES.iter().find(|entry| entry.1 == *id);
            assert_eq!(listed.map(|entry| entry.2 as usize), Some(*at), "{name}");
        }
    }

    #[test]
    fn diagnostic_names_match_the_handler_slots() {
        for (native, name) in native_labels() {
            assert_eq!(native_name(native as usize), name, "{native:?}");
        }
        assert_eq!(native_name(TOTAL_NATIVES), "?");
    }

    /// A camera's axes are orthonormal and right-handed (right × forward = up), and level at heading 0 it looks
    /// along +y with up +z.
    #[test]
    fn camera_axes() {
        assert_eq!(axes([0.0; 3]), [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [-0.0, 1.0, 0.0]]);
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let [up, right, forward] = axes([0.3, -0.2, 2.1]);
        for (a, b) in [(up, right), (up, forward), (right, forward)] {
            assert!(dot(a, b).abs() < 1e-6);
        }
        for v in [up, right, forward] {
            assert!((dot(v, v) - 1.0).abs() < 1e-6);
        }
        let cross = [right[1] * forward[2] - right[2] * forward[1], right[2] * forward[0] - right[0] * forward[2], right[0] * forward[1] - right[1] * forward[0]];
        assert!(dot(cross, up) > 0.999_999);
    }

    #[test]
    fn a_tour_that_lost_its_hook_reports_lost_whatever_else_was_asked_for() {
        use InstallLoss::*;

        let cases = [
            ("a camera flight", false, true, true, false, false, Flight),
            ("the bench route", true, false, true, false, false, Downtown),
            ("a tour with the seat reader on", false, false, true, true, false, Tour),
            ("nothing but the seat reader", false, false, false, true, false, Seat),
            ("the seat reader with asi mods", false, false, false, true, true, Seat),
            ("nothing but asi mods", false, false, false, false, true, Asi),
            ("nothing but the camera", false, false, false, false, false, Camera),
        ];
        for (case, downtown, flight, tour, seat, asi, want) in cases {
            assert_eq!(
                install_loss(downtown, flight, tour, seat, asi),
                want,
                "case {case}"
            );
        }
    }

    /// VISE's jump holds the script entry at the start and a mod takes it off before the mods' own install.
    #[test]
    #[ignore = "title: needs the title's game_scarlett_master.exe in config.toml's game, and a process of its own"]
    fn the_seat_and_camera_come_with_the_mods_when_the_entry_was_taken_at_the_start() {
        let game = jaxe_core::paths::configured("game").expect("game in config.toml");
        let exe = std::fs::read(game.join("game_scarlett_master.exe")).expect("the executable");
        let info = jaxe_pe::ImageInfo::parse(&exe).unwrap();
        let size = info.size_of_image as usize;
        // SAFETY: a new private mapping of the image's size, kept for the process, filled from the file.
        let base = unsafe {
            let at = libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0);
            assert_ne!(at, libc::MAP_FAILED);
            let image = std::slice::from_raw_parts_mut(at.cast::<u8>(), size);
            image[..0x1000].copy_from_slice(&exe[..0x1000]);
            for s in &info.sections {
                let (rva, from, len) = (s.rva as usize, s.file_offset as usize, s.file_size.min(s.virtual_size) as usize);
                image[rva..rva + len].copy_from_slice(&exe[from..from + len]);
            }
            at as usize
        };
        // SAFETY: inside that mapping, which nothing runs.
        let head = |bytes: &[u8]| unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), (base + SCRIPT_INTERPRET) as *mut u8, bytes.len());
        };
        let mut jump = [0x90u8; SCRIPT_INTERPRET_HEAD.len()];
        jump[..14].copy_from_slice(&[0xff, 0x25, 0, 0, 0, 0, 0x60, 0x79, 0xd1, 0x6a, 0xdb, 0x7f, 0, 0]);
        rico::settings::install(rico::settings::Settings {
            keyboard_mouse: true,
            style: rico::settings::Style::Western,
            key_binds: rico::settings::KeyBinds::BuiltIn,
            mouse_tune: None,
            mouse_invert_y: false,
            vehicle_auto_centre: rico::settings::AutoCentre::Auto,
            rico: Default::default(),
        });
        crate::settings::install_alone(crate::settings::Settings { frame_generation: true, ..Default::default() });

        head(&jump);
        // SAFETY: the mapping above; no title thread exists.
        unsafe { install_asked(base, &info, || 0) };
        assert!(HOOK.get().is_none());
        assert_eq!(MISSED.get(), Some(&Missed { seat: true, camera: true }));
        // Still taken: the mods learn it as before, and nothing is half in.
        // SAFETY: as above.
        assert!(unsafe { ensure_mod_tick(base, &info) }.is_err());
        assert!(HOOK.get().is_none());

        head(&SCRIPT_INTERPRET_HEAD);
        // SAFETY: as above.
        unsafe { ensure_mod_tick(base, &info) }.unwrap();
        let hook = HOOK.get().unwrap();
        assert!(hook.seat && hook.camera && !hook.flight && !hook.downtown);
        for native in [Native::PlayerPedId, Native::GetSelectedPedWeapon, Native::IsGameplayCamRendering] {
            assert_ne!(hook.handlers[native as usize], 0, "{native:?}");
        }
    }

    #[test]
    fn a_script_is_found_by_the_id_the_title_gives() {
        extern "win64" fn none(id: *mut u32) {
            // SAFETY: the caller's local.
            unsafe { id.write(0) };
        }
        extern "win64" fn some(id: *mut u32) {
            // SAFETY: the caller's local.
            unsafe { id.write(7) };
        }
        // SAFETY: functions of that shape.
        unsafe {
            assert!(!script_is_found(none as *const () as usize));
            assert!(script_is_found(some as *const () as usize));
        }
    }

    #[test]
    fn mod_native_calls_use_the_win64_context_and_aligned_result_scratch() {
        extern "win64" fn handler(raw: *mut Context) {
            // SAFETY: mod_call supplies 32 argument cells and 16 result cells.
            unsafe {
                let ctx = &mut *raw;
                let result = ctx.ret;
                result.write(ctx.argc as u64);
                result.add(1).write(*ctx.args.add(31));
                result.add(2).write((ctx.args as u64 | ctx.ret as u64) & 31);
                result.add(3).write(*ctx.args);
                result.add(15).write(0xff);
            }
        }
        let args: [u64; 32] = std::array::from_fn(|i| 50 + i as u64);
        let result = unsafe { mod_call(handler as *const () as usize, &args) };
        assert_eq!(result, [32, 81, 0, 50]);
    }

    #[test]
    fn mod_call_16_preserves_all_sixteen_result_cells() {
        extern "win64" fn handler(raw: *mut Context) {
            // SAFETY: mod_call_16 supplies 32 aligned argument cells and 16 aligned result cells.
            unsafe {
                let ctx = &mut *raw;
                let align_bits = (ctx.args as u64 | ctx.ret as u64) & 31;
                assert_eq!(align_bits, 0);
                for i in 0..16 {
                    let arg = *ctx.args.add(i * 2);
                    ctx.ret
                        .add(i)
                        .write(((ctx.argc as u64) << 32) | ((i as u64) << 16) | arg);
                }
            }
        }
        let args: [u64; 32] = std::array::from_fn(|i| 100 + i as u64);
        let result = unsafe { mod_call_16(handler as *const () as usize, &args) };
        let want: [u64; 16] =
            std::array::from_fn(|i| (32u64 << 32) | ((i as u64) << 16) | (100 + (i * 2) as u64));
        assert_eq!(result, want);
    }

    #[test]
    fn mod_call_sets_retc_to_four_and_quarantines_after_three_faults() {
        static CALLS: AtomicU32 = AtomicU32::new(0);

        extern "win64" fn check_retc(raw: *mut Context) {
            // SAFETY: `mod_call_16_guarded_with` provides a valid `Context`.
            unsafe {
                let ctx = &mut *raw;
                ctx.ret.write(u64::from(ctx.retc));
                ctx.ret.add(1).write(ctx.argc as u64);
            }
        }

        extern "win64" fn faulting_native(_raw: *mut Context) {
            CALLS.fetch_add(1, Ordering::Relaxed);
            // SAFETY: intentional null dereference inside guarded native test.
            unsafe {
                let _ = std::ptr::read_volatile(std::ptr::null::<u64>());
            }
        }

        let tracker = NativeFaultTracker::new();
        let good_hash = 0x1111_2222_3333_4444u64;
        let bad_hash = 0xDEAD_BEEF_CAFE_BABEu64;

        // SAFETY: `check_retc` is a valid Win64 native handler.
        let ok = unsafe {
            mod_call_16_guarded_with(&tracker, good_hash, check_retc as *const () as usize, &[7, 8])
        };
        assert_eq!(ok.unwrap()[..2], [4, 2]);
        assert!(!tracker.is_quarantined(good_hash));

        CALLS.store(0, Ordering::Relaxed);
        for attempt in 1..=NATIVE_FAULT_CUTOFF {
            // SAFETY: `faulting_native` fault is caught by `call_win64_guarded`.
            let res = unsafe {
                mod_call_16_guarded_with(
                    &tracker,
                    bad_hash,
                    faulting_native as *const () as usize,
                    &[],
                )
            };
            assert_eq!(
                res,
                Err(NativeFault::Signal(libc::SIGSEGV as u32)),
                "attempt {attempt}"
            );
            assert_eq!(tracker.fault_count(bad_hash), attempt);
        }
        assert!(tracker.is_quarantined(bad_hash));
        assert_eq!(CALLS.load(Ordering::Relaxed), NATIVE_FAULT_CUTOFF);

        // SAFETY: handler must not even be entered once quarantined.
        let blocked = unsafe {
            mod_call_16_guarded_with(
                &tracker,
                bad_hash,
                faulting_native as *const () as usize,
                &[],
            )
        };
        assert_eq!(blocked, Err(NativeFault::Quarantined));
        assert_eq!(CALLS.load(Ordering::Relaxed), NATIVE_FAULT_CUTOFF);

        // SAFETY: valid and intentionally faulting handlers tested under recovery.
        unsafe {
            assert_eq!(
                mod_call_16_guarded_with(&tracker, good_hash, check_retc as *const () as usize, &[])
                    .unwrap()[0],
                4
            );
            assert_eq!(mod_call(faulting_native as *const () as usize, &[]), [0; 4]);
        }
    }

    #[test]
    fn mod_thread_election_confirms_after_60_frames_sticks_and_fails_over_after_90() {
        let mut election = ModThreadElection::new();
        for f in 100..100 + MOD_ELECT_FRAMES {
            assert!(!election.observe(f, 10), "frame {f} still confirming");
            assert!(!election.observe(f, 10), "duplicate hit on frame {f}");
            if f % 3 == 0 {
                assert!(!election.observe(f, 20));
                assert!(!election.observe(f, 20));
            }
            assert_eq!(election.elected(), None);
        }
        let confirm_frame = 100 + MOD_ELECT_FRAMES;
        assert!(election.observe(confirm_frame, 10));
        assert_eq!(election.elected(), Some(10));

        let sticky_cases = [
            ("rival immediately after election", confirm_frame + 1, 20, false, Some(10)),
            ("elected thread refreshes last_seen", confirm_frame + 5, 10, true, Some(10)),
            ("rival at 89 idle frames still blocked", confirm_frame + 5 + MOD_LOST_FRAMES - 1, 20, false, Some(10)),
            ("rival at 90 idle frames triggers failover", confirm_frame + 5 + MOD_LOST_FRAMES, 20, false, None),
        ];
        for (name, frame, tid, want_owns, want_elected) in sticky_cases {
            assert_eq!(election.observe(frame, tid), want_owns, "case {name}");
            assert_eq!(election.elected(), want_elected, "elected after {name}");
        }

        let failover_frame = confirm_frame + 5 + MOD_LOST_FRAMES;
        for f in (failover_frame + 1)..(failover_frame + MOD_ELECT_FRAMES) {
            assert!(!election.observe(f, 20));
        }
        assert!(election.observe(failover_frame + MOD_ELECT_FRAMES, 20));
        assert_eq!(election.elected(), Some(20));

        let mut tie = ModThreadElection::new();
        for f in 0..MOD_ELECT_FRAMES {
            assert!(!tie.observe(f, 30));
            if f > 0 {
                assert!(!tie.observe(f, 50));
            }
        }
        assert!(!tie.observe(MOD_ELECT_FRAMES, 50));
        assert_eq!(tie.elected(), Some(30));
        assert!(tie.observe(MOD_ELECT_FRAMES, 30));
    }

    #[test]
    fn current_script_thread_tracks_active_scope_and_restores_on_unwind() {
        assert_eq!(current_script_thread(), 0);
        with_current_script_thread(0x7000_1111, || {
            assert_eq!(current_script_thread(), 0x7000_1111);
            assert_eq!(std::thread::spawn(current_script_thread).join().unwrap(), 0);
            let nested = std::panic::catch_unwind(|| {
                with_current_script_thread(0x7000_2222, || {
                    assert_eq!(current_script_thread(), 0x7000_2222);
                    panic!("unwind tick");
                });
            });
            assert!(nested.is_err());
            assert_eq!(current_script_thread(), 0x7000_1111);
        });
        assert_eq!(current_script_thread(), 0);
    }

    fn handler(id: u64, short_js: bool) -> Vec<u8> {
        let mut f = vec![
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x38, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE,
        ];
        let body = [0x90u8; 20];
        let js_at = f.len();
        f.extend(if short_js {
            vec![0x78, 0]
        } else {
            vec![0x0F, 0x88, 0, 0, 0, 0]
        });
        f.extend(body);
        f.extend([0x48, 0x83, 0xC4, 0x38, 0x5F, 0x5E, 0xC3]);
        let id_at = f.len();
        let rel = id_at - (js_at + if short_js { 2 } else { 6 });
        if short_js {
            f[js_at + 1] = rel as u8;
        } else {
            f[js_at + 2..js_at + 6].copy_from_slice(&(rel as u32).to_le_bytes());
        }
        f.extend([0x48, 0x8B, 0x06, 0x48, 0xB9]);
        f.extend(id.to_le_bytes());
        f.extend([0x48, 0x89, 0x08, 0xEB, 0x00, 0xCC, 0xCC, 0xCC]);
        f
    }

    #[test]
    fn handlers_are_found_by_their_ids_once_and_in_shape() {
        let mut image = vec![0xCCu8; 0x400];
        let mut functions = Vec::new();
        let mut place = |image: &mut Vec<u8>, code: Vec<u8>| {
            let at = image.len();
            image.extend(&code);
            image.resize(image.len().next_multiple_of(16), 0xCC);
            functions.push((at as u32, (at + code.len()) as u32));
            at
        };
        let a = place(&mut image, handler(0x1111_2222_3333_4444, true));
        let b = place(&mut image, handler(0x5555_6666_7777_8888, false));
        let mut bare = vec![
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x83, 0x79, 0x10, 0x00, 0x78, 0,
        ];
        bare.extend([0x90u8; 8]);
        bare.extend([0x48, 0x83, 0xC4, 0x20, 0x5E, 0xC3]);
        bare[10] = (bare.len() - 11) as u8;
        bare.extend([0x48, 0x8B, 0x01, 0x48, 0xB9]);
        bare.extend(0xDDDD_u64.to_le_bytes());
        bare.extend([0x48, 0x89, 0x08, 0xEB, 0x00]);
        let c = place(&mut image, bare);
        place(&mut image, handler(0x9999, true));
        place(&mut image, handler(0x9999, true));
        let mut other = handler(0xAAAA, true);
        other[6] = 0x90;
        place(&mut image, other);
        let loose = image.len();
        image.extend(handler(0xBBBB, true));
        let _ = loose;
        image.resize(image.len() + 0x40, 0xCC);
        let text = 0x400..image.len();
        let ids = [
            0x1111_2222_3333_4444,
            0x5555_6666_7777_8888,
            0x9999,
            0xAAAA,
            0xBBBB,
            0xCCCC,
            0xDDDD,
        ];
        let found = find_handlers(&image, text, &functions, &ids);
        assert_eq!(found[0], Ok(a));
        assert_eq!(found[1], Ok(b));
        assert!(
            found[2]
                .as_ref()
                .is_err_and(|e| e.contains("found 2 times")),
            "{found:?}"
        );
        assert!(
            found[3]
                .as_ref()
                .is_err_and(|e| e.contains("does not start")),
            "{found:?}"
        );
        assert!(
            found[4]
                .as_ref()
                .is_err_and(|e| e.contains("in no function")),
            "{found:?}"
        );
        assert!(
            found[5]
                .as_ref()
                .is_err_and(|e| e.contains("found 0 times")),
            "{found:?}"
        );
        assert_eq!(found[6], Ok(c));
    }
    /// The `48 B9 <id>` count and site at the edges of the code (no `.pdata` here: an id found once
    /// ends in "in no function" at its site).
    #[test]
    fn find_handlers_counts_each_id_at_the_edges_of_the_code() {
        enum Want {
            Times(usize),
            At(usize),
        }
        use Want::{At, Times};
        let id = 0x0102_0304_0506_0708u64;
        let other = 0x1112_1314_1516_1718u64;
        let mov = |id: u64| [&[0x48u8, 0xB9][..], &id.to_le_bytes()].concat();
        let nops = |n: usize| vec![0x90u8; n];
        let b9 = [&[0xB9u8][..], &id.to_le_bytes(), &[0x90]].concat();
        // (name, image, text start, ids, wanted per id)
        type Case = (&'static str, Vec<u8>, usize, Vec<u64>, Vec<Want>);
        let cases: Vec<Case> = vec![
            ("ends at the last byte", [nops(3), mov(id)].concat(), 0, vec![id], vec![At(3)]),
            ("exactly one pattern", mov(id), 0, vec![id], vec![At(0)]),
            ("a byte short", [nops(3), mov(id)[..9].into()].concat(), 0, vec![id], vec![Times(0)]),
            ("twice", [mov(id), nops(4), mov(id)].concat(), 0, vec![id], vec![Times(2)]),
            ("B9 at offset 0", b9, 0, vec![id], vec![Times(0)]),
            ("48 before the prefix", [vec![0x48], mov(id)].concat(), 0, vec![id], vec![At(1)]),
            (
                "back to back",
                [mov(id), mov(other)].concat(),
                0,
                vec![id, other],
                vec![At(0), At(10)],
            ),
            (
                "prefix inside the window of the one before",
                [vec![0x48, 0xB9], mov(id)].concat(),
                0,
                vec![id],
                vec![At(2)],
            ),
            ("empty", Vec::new(), 0, vec![id], vec![Times(0)]),
            ("shorter than one pattern", vec![0x48, 0xB9, 1, 2, 3, 4, 5], 0, vec![id], vec![Times(0)]),
            ("text after it", [mov(id), nops(4)].concat(), 10, vec![id], vec![Times(0)]),
            ("sites count from the image", [nops(6), mov(id)].concat(), 2, vec![id], vec![At(6)]),
        ];
        for (name, image, start, ids, want) in cases {
            let found = find_handlers(&image, start..image.len(), &[], &ids);
            assert_eq!(found.len(), want.len(), "case {name}");
            for (got, want) in found.iter().zip(&want) {
                let err = got.as_ref().expect_err(name);
                let needle = match want {
                    Times(n) => format!("found {n} times"),
                    At(site) => format!("at +{site:#x}: in no function"),
                };
                assert!(err.contains(&needle), "case {name}: {err}");
            }
        }
    }
    /// The ids `discover_all_handlers` takes from the code: each once, none zero, none that the text
    /// range cuts off. The first function sits at `0x40`; the text range may start later or end earlier.
    #[test]
    fn discover_all_handlers_takes_each_id_once_at_the_edges_of_the_code() {
        const PAD: usize = 0x40;
        let (a, b) = (0x0102_0304_0506_0708u64, 0x1112_1314_1516_1718u64);
        let mov = |id: u64| [&[0x48u8, 0xB9][..], &id.to_le_bytes()].concat();
        // A handler whose last byte is the last byte of its `mov rcx, id`.
        let ending = |id: u64| {
            let mut f = handler(id, true);
            f.truncate(f.len() - 8);
            f
        };
        let len = ending(a).len();
        // `48 48 B9`: the byte before the `mov` is a `48` (the ModRM byte of the `mov rax, [rsi]` before it).
        let mut doubled = ending(a);
        doubled[len - 11] = 0x48;
        // The `83 79 10 00` of the handler's shape is gone.
        let mut headless = ending(a);
        headless[6] = 0x90;
        // (name, functions, bytes after them, text start skipped after the first function's start,
        // text end cut from the image's end, wanted ids with their function's index)
        type Case = (&'static str, Vec<Vec<u8>>, Vec<u8>, usize, usize, Vec<(u64, usize)>);
        let cases: Vec<Case> = vec![
            ("ends at the last byte", vec![ending(a)], vec![], 0, 0, vec![(a, 0)]),
            ("text ends a byte short", vec![ending(a)], vec![], 0, 1, vec![]),
            ("image ends a byte short", vec![ending(a)[..len - 1].into()], vec![], 0, 0, vec![]),
            ("exactly one pattern", vec![ending(a)], vec![], len - 10, 0, vec![(a, 0)]),
            ("text starts a byte late", vec![ending(a)], vec![], len - 9, 0, vec![]),
            ("seven bytes of text", vec![ending(a)], vec![], len - 7, 0, vec![]),
            ("empty text", vec![ending(a)], vec![], len, 0, vec![]),
            ("48 after the id", vec![ending(a)], vec![0x48], 0, 0, vec![(a, 0)]),
            ("48 B9 after the id", vec![ending(a)], vec![0x48, 0xB9], 0, 0, vec![(a, 0)]),
            (
                "48 B9 and seven bytes after the id",
                vec![ending(a)],
                vec![0x48, 0xB9, 1, 2, 3, 4, 5, 6, 7],
                0,
                0,
                vec![(a, 0)],
            ),
            ("48 48 B9", vec![doubled], vec![], 0, 0, vec![(a, 0)]),
            ("two ids", vec![ending(a), ending(b)], vec![], 0, 0, vec![(a, 0), (b, 1)]),
            (
                "a second site of an id",
                vec![ending(a), ending(a), ending(b)],
                vec![],
                0,
                0,
                vec![(b, 2)],
            ),
            ("a second site in no function", vec![ending(a)], mov(a), 0, 0, vec![]),
            (
                "two sites back to back",
                vec![[ending(a), mov(b)].concat(), ending(b)],
                vec![],
                0,
                0,
                vec![(a, 0)],
            ),
            ("id zero", vec![ending(0)], vec![], 0, 0, vec![]),
            ("a function that does not start as a handler", vec![headless], vec![], 0, 0, vec![]),
            ("id zero after another id", vec![ending(a), ending(0)], vec![], 0, 0, vec![(a, 0)]),
            ("a site outside every function", vec![ending(a)[..len - 10].into()], mov(a), 0, 0, vec![]),
        ];
        for (name, parts, after, skip, cut, want) in cases {
            let mut image = vec![0xCCu8; PAD];
            let mut functions = Vec::new();
            let mut starts = Vec::new();
            for part in &parts {
                starts.push(image.len());
                functions.push((image.len() as u32, (image.len() + part.len()) as u32));
                image.extend(part);
            }
            image.extend(after);
            let found = discover_all_handlers(&image, PAD + skip..image.len() - cut, &functions);
            let want: std::collections::HashMap<u64, usize> =
                want.iter().map(|&(id, n)| (id, starts[n])).collect();
            assert_eq!(found, want, "case {name}");
        }
        let image = ending(a);
        let past = image.len() + 1..image.len() + 11;
        assert!(discover_all_handlers(&image, past, &[(0, image.len() as u32)]).is_empty());
    }
    #[test]
    fn the_stub_ticks_on_a_new_frame_with_the_callers_rcx_and_goes_straight_on_otherwise() {
        static FRAME: AtomicU32 = AtomicU32::new(0);
        static TICKS: AtomicU32 = AtomicU32::new(0);
        static ARG: AtomicUsize = AtomicUsize::new(0);
        static STUB: AtomicUsize = AtomicUsize::new(0);
        extern "win64" fn tick(arg: usize) {
            TICKS.fetch_add(1, Ordering::Relaxed);
            ARG.store(arg, Ordering::Relaxed);
            let last = (STUB.load(Ordering::Relaxed) + PAGE + D_LAST_FRAME) as *mut u32;
            // SAFETY: the stub's data page, which lives for the process.
            unsafe { AtomicU32::from_ptr(last) }.store(FRAME.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        let mut body = vec![0x90u8; 14];
        body.push(0xc3);
        let target = jaxe_linux::mem::code(&body).unwrap().as_ptr() as usize;
        // SAFETY: the 14 bytes are whole nops; the frame cell and `tick` live as long as the stub.
        let stub = unsafe { Stub::build_with_head(target, FRAME.as_ptr() as usize, tick as *const () as usize, 14) }.unwrap();
        STUB.store(stub.entry(), Ordering::Relaxed);
        // SAFETY: the stub is win64 code that ends in the `ret` above.
        let call: extern "win64" fn(usize) = unsafe { std::mem::transmute(stub.entry()) };
        let ticks = || TICKS.load(Ordering::Relaxed);

        FRAME.store(5, Ordering::Relaxed);
        call(0x1234);
        assert_eq!((ticks(), ARG.load(Ordering::Relaxed)), (1, 0x1234), "a new frame ticks, with the caller's rcx");
        call(0x5678);
        assert_eq!(ticks(), 1, "the same frame goes straight on");
        FRAME.store(6, Ordering::Relaxed);
        call(0x9abc);
        assert_eq!((ticks(), ARG.load(Ordering::Relaxed)), (2, 0x9abc), "the next frame ticks again");
        stub.hold();
        FRAME.store(7, Ordering::Relaxed);
        call(1);
        call(2);
        assert_eq!(ticks(), 2, "held: no more ticks");
    }

    static TICKS: AtomicU32 = AtomicU32::new(0);
    static TICK_ARG: AtomicUsize = AtomicUsize::new(0);
    static IN_STUB: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
    static UNWOUND: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

    /// Rust's frames have no Windows unwind data, so the walk starts at the stub's.
    #[unsafe(naked)]
    extern "win64" fn noting_tick(_thread: usize) {
        std::arch::naked_asm!(
            "mov rax, [rsp]",
            "mov [rip + {at}], rax",
            "lea rax, [rsp + 8]",
            "mov [rip + {at} + 8], rax",
            "jmp {tick}",
            at = sym IN_STUB,
            tick = sym test_tick,
        )
    }

    extern "win64" fn test_tick(thread: usize) {
        TICKS.fetch_add(1, Ordering::SeqCst);
        TICK_ARG.store(thread, Ordering::SeqCst);
        let rip = IN_STUB[0].load(Ordering::SeqCst);
        let rsp = IN_STUB[1].load(Ordering::SeqCst);
        let unwound = jaxe_loader::caller(rip, rsp).unwrap_or_default();
        UNWOUND[0].store(unwound[0], Ordering::SeqCst);
        UNWOUND[1].store(unwound[1], Ordering::SeqCst);
        // SAFETY: only volatile registers are written, all declared.
        unsafe {
            std::arch::asm!(
                "mov rax, -1", "mov rcx, -1", "mov rdx, -1", "mov r8, -1", "mov r9, -1", "mov r10, -1", "mov r11, -1",
                "pcmpeqd xmm0, xmm0", "pcmpeqd xmm1, xmm1", "pcmpeqd xmm2, xmm2", "pcmpeqd xmm3, xmm3", "pcmpeqd xmm4, xmm4", "pcmpeqd xmm5, xmm5",
                "cmp rax, rax",
                out("rax") _, out("rcx") _, out("rdx") _, out("r8") _, out("r9") _, out("r10") _, out("r11") _,
                out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _, out("xmm4") _, out("xmm5") _,
            );
        }
    }

    #[test]
    fn the_stub_keeps_registers_and_unwinds_to_the_caller() {
        const HEAD: [u8; 14] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x30];
        let mut f = HEAD.to_vec();
        f.extend([
            0x49, 0x89, 0x09, 0x49, 0x89, 0x51, 0x08, 0x4D, 0x89, 0x41, 0x10,
        ]);
        f.extend([
            0x48, 0x8B, 0x84, 0x24, 0x90, 0, 0, 0, 0x49, 0x89, 0x41, 0x18,
        ]);
        f.extend([
            0x48, 0x8B, 0x84, 0x24, 0x98, 0, 0, 0, 0x49, 0x89, 0x41, 0x20,
        ]);
        for (n, modrm) in [0x41u8, 0x49, 0x51, 0x59, 0x61, 0x69]
            .into_iter()
            .enumerate()
        {
            f.extend([0x41, 0x0F, 0x11, modrm, 0x28 + 0x10 * n as u8]);
        }
        f.extend([
            0x4D, 0x89, 0x91, 0x88, 0, 0, 0, 0x4D, 0x89, 0x99, 0x90, 0, 0, 0,
        ]);
        f.extend([
            0x48, 0x83, 0xC4, 0x30, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5E, 0x41, 0x5F,
            0xC3,
        ]);
        let target = jaxe_linux::mem::code(&f).unwrap().as_ptr() as usize;
        let frame = Box::leak(Box::new(AtomicU32::new(7)));
        // SAFETY: the function's first 14 bytes are the prologue; the cell lives forever.
        let stub = unsafe {
            Stub::build_with_head(
                target,
                frame.as_ptr() as usize,
                noting_tick as extern "win64" fn(usize) as usize,
                HEAD.len(),
            )
            .unwrap()
        };
        // SAFETY: nothing runs the function meanwhile.
        unsafe { stub.patch().unwrap() };

        let call = |out: &mut [u64; 0x98 / 8], record: &mut [usize; 2]| {
            let regs: [u64; 6] = [0x1111, 0x2222, 0x3333, 0x5555, 0x6666, 0xAAAA];
            // SAFETY: SSE2 is x86-64's baseline.
            let x: [__m128i; 6] = std::array::from_fn(|n| unsafe {
                _mm_set_epi64x(0x100 + n as i64, 0x200 + n as i64)
            });
            // SAFETY: calls the hooked function with the win64 convention: four registers, two
            // stack arguments above the 32 bytes of home space; everything volatile clobbered.
            unsafe {
                std::arch::asm!(
                    "sub rsp, 0x30",
                    "mov [rsp+0x20], rdi",
                    "mov [rsp+0x28], r13",
                    "mov [rsi], rsp",
                    "lea rax, [rip + 2f]",
                    "mov [rsi+8], rax",
                    "call r12",
                    "2:",
                    "add rsp, 0x30",
                    in("r12") target, in("rsi") record.as_mut_ptr(), in("rdi") regs[3], in("r13") regs[4],
                    in("rcx") regs[0], in("rdx") regs[1], in("r8") regs[2], in("r9") out.as_mut_ptr(),
                    in("r10") regs[5], in("r11") regs[5] + 1,
                    in("xmm0") x[0], in("xmm1") x[1], in("xmm2") x[2], in("xmm3") x[3], in("xmm4") x[4], in("xmm5") x[5],
                    clobber_abi("win64"),
                );
            }
            assert_eq!(out[..5], regs[..5]);
            for (n, x) in x.iter().enumerate() {
                let mut want = [0u64; 2];
                // SAFETY: a 16-byte store into our array.
                unsafe { _mm_storeu_si128(want.as_mut_ptr().cast(), *x) };
                assert_eq!(out[5 + 2 * n..7 + 2 * n], want, "xmm{n}");
            }
            assert_eq!(out[0x88 / 8..], [regs[5], regs[5] + 1], "r10, r11");
        };
        let mut out = [0u64; 0x98 / 8];
        let mut record = [0usize; 2];
        call(&mut out, &mut record);
        assert_eq!(TICKS.load(Ordering::SeqCst), 1, "a new frame: one tick");
        assert_eq!(
            TICK_ARG.load(Ordering::SeqCst),
            0x1111,
            "the tick has the call's rcx"
        );
        assert_eq!(
            UNWOUND[0].load(Ordering::SeqCst),
            record[0],
            "unwound to the caller's stack pointer"
        );
        assert_eq!(
            UNWOUND[1].load(Ordering::SeqCst),
            record[1],
            "unwound to the caller's return address"
        );
        stub.last_frame().store(7, Ordering::SeqCst);
        call(&mut out, &mut record);
        assert_eq!(TICKS.load(Ordering::SeqCst), 1, "the same frame: no tick");
        frame.store(8, Ordering::SeqCst);
        call(&mut out, &mut record);
        assert_eq!(TICKS.load(Ordering::SeqCst), 2, "the next frame: a tick");
        stub.hold();
        frame.store(9, Ordering::SeqCst);
        call(&mut out, &mut record);
        assert_eq!(TICKS.load(Ordering::SeqCst), 2, "held: no more ticks");
    }
}
