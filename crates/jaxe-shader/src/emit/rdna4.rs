//! Optional native Radeon experiments, selected from the actual D3D12 adapter.
//! The launcher passes the same setting during preparation and play.
use std::sync::atomic::{AtomicU32, Ordering};

pub const TILES: u32 = 1;
pub const DISPATCH: u32 = 2;
pub const PROBE: u32 = 4;
pub const LIMIT: u32 = 8;
pub const MESH: u32 = 16;
pub const MIPS: u32 = 32;
pub const PREBUILD: u32 = 64;
pub const PLACE: u32 = 128;
pub const DXC: u32 = 256;
const ALL: u32 = TILES | DISPATCH | PROBE | LIMIT | MESH | MIPS | PREBUILD | PLACE | DXC;
// Internal adapter marker. A zero trial mask can also mean an explicit opt-out.
const NATIVE: u32 = 1 << 31;
static ACTIVE: AtomicU32 = AtomicU32::new(0);

fn native(vendor: u32, device: u32, wine: bool) -> bool {
    !wine && vendor == 0x1002 && matches!(device, 0x7550 | 0x7590)
}

fn select(vendor: u32, device: u32, wine: bool, value: &str) -> u32 {
    if !native(vendor, device, wine) {
        return 0;
    }
    // The launcher leaves the override unset for the normal profile.
    if value.trim().is_empty() || value.trim() == "auto" {
        return ALL;
    }
    let mut flags = 0;
    for name in value.split(',').map(str::trim) {
        flags |= match name {
            "1" | "all" => ALL,
            "tiles" => TILES,
            "dispatch" => DISPATCH,
            "probe" => PROBE,
            "limit" => LIMIT,
            "mesh" => MESH,
            "mips" => MIPS,
            "prebuild" => PREBUILD,
            "place" => PLACE,
            "dxc" => DXC,
            _ => return 0,
        };
    }
    flags
}

pub fn configure(vendor: u32, device: u32, wine: bool) -> u32 {
    let value = std::env::var("JAXE_RDNA4").unwrap_or_default();
    let flags = select(vendor, device, wine, &value.to_ascii_lowercase());
    let adapter = if native(vendor, device, wine) { NATIVE } else { 0 };
    ACTIVE.store(adapter | flags, Ordering::Release);
    flags
}

/// Other adapters keep the shared allocator's normal demand-zero policy.
#[inline]
pub fn allow_mip_demand_zero() -> bool {
    let state = ACTIVE.load(Ordering::Acquire);
    state & NATIVE == 0 || state & MIPS != 0
}

#[inline]
pub fn enabled(flag: u32) -> bool {
    ACTIVE.load(Ordering::Acquire) & flag != 0
}

/// The same 32 classified lighting programs that already use loop folding.
/// Never widen to arbitrary shader stages or replacement bytecode.
pub fn lighting(hash: u64) -> bool {
    super::FOLDED_PROGRAMS.binary_search(&hash).is_ok()
}

/// Raymarched light kernels are tracked separately for join splitting.
pub fn placement(hash: u64) -> bool {
    super::SPLIT_RAYMARCHED.binary_search(&hash).is_ok()
}

#[test]
fn native_navi_44_and_48_default_to_all_and_allow_individual_overrides() {
    for gpu in [0x7550, 0x7590] {
        for value in ["", " ", "auto", "all", "1"] {
            assert_eq!(select(0x1002, gpu, false, value), ALL);
            assert_eq!(select(0x1002, gpu, true, value), 0);
            assert_eq!(select(0x10de, gpu, false, value), 0);
            assert_eq!(select(0x1002, 0x744c, false, value), 0);
        }
        assert_eq!(select(0x1002, gpu, false, "tiles, mips"), TILES | MIPS);
        assert_eq!(select(0x1002, gpu, false, "place,x"), 0);
        for value in ["0", "off", "all,off", "tiles,"] {
            assert_eq!(select(0x1002, gpu, false, value), 0);
        }
    }
    assert_eq!(select(0x1002, 0x755f, false, "1"), 0);
    assert!(placement(0x9c15f00bc28065f6));
    assert!(!placement(0xc7feccae4e01e454));
    assert!(lighting(0xc7feccae4e01e454));
    assert!(!lighting(super::probe::ACTIVATE_RAYS));
}
