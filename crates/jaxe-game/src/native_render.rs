//! Graphics-context ABI of the 1.0.2.1 Series executable only. Offsets are
//! relative to the engine context, except the executable-relative entry
//! points and globals. The title still owns context creation and state flush.

pub mod commands;

pub const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
pub const PENDING: usize = 0x20;
pub const CALLBACK_COUNTER: usize = 0x12198;
pub const CALLBACK: usize = 0x122c0;
pub const CALLBACK_DATA: usize = 0x122c8;
pub const CALLBACK_STEP: u32 = 1 << 26;
// Executable section on this build. Reject callbacks installed outside the title.
pub const TEXT: std::ops::Range<usize> = 0x1000..0x5f40966;
pub const TOPOLOGY: usize = 0x1237d;
pub const INDEX_BUFFER: usize = 0x12638;
pub const INDEX_DIRTY: u64 = 1 << 24;
pub const GRAPHICS_DIRTY: usize = 0x12520;
pub const COMPUTE_DIRTY: usize = 0x12528;
pub const GRAPHICS_ACTIVE: usize = 0x121a4;
pub const GRAPHICS_PROGRAM: usize = 0x32148;
pub const GRAPHICS_BLOCK: usize = 0x12780;
pub const ASYNC_BLOCK: usize = 0x12300;
pub const LIST: usize = 0x48;
pub const SHARED: u64 = 0x0070_0000_f0ff;
pub const NEEDS_CALLBACK: u64 = 0x0300_0000_0000;
pub const GRAPHICS_MASK: u64 = 0x03ff_fffd_ffff;
pub const COMPUTE_MASK: u64 = 0x0372_0002_f0ff;

pub const BIND_GRAPHICS: usize = 0x32520;
pub const BIND_GRAPHICS_ROOTS: usize = 0x32130;
pub const BIND_COMPUTE: usize = 0x248c2a0;
pub const BIND_ASYNC: usize = 0x248c6b0;
pub const ACQUIRE_GRAPHICS: usize = 0x188430;
pub const ACQUIRE_ASYNC: usize = 0x2474a90;
pub const FLUSH_BARRIERS: usize = 0x4e34010;
pub const FLUSH_ASYNC: usize = 0x4da6190;
pub const ARGUMENT_ARENA: usize = 0x75df108;
pub const ARGUMENT_BASE: usize = 0x75df140;
pub const VERTICES: usize = 0x75e75d8;
pub const INDICES: usize = 0x75e75e0;
pub const ASYNC: usize = 0x75e75e8;
pub const GROUPS: usize = 0x75e75f0;
pub const MESH: usize = 0x75e75f8;
pub const QUAD_INDICES: usize = 0x75e77c8;
pub const FAN_INDICES: usize = 0x75e77d0;

// Whole, position-independent register saves at each entry. A startup
// mismatch leaves the entire native front end disabled.
const A: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
const B: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54];
const C: &[u8] = &[0x41, 0x56, 0x56, 0x57, 0x53];
const D: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x56];

pub const SITES: [(usize, &[u8]); 16] = [
    (0xbfa70, A),
    (0x274750, A),
    (0x248ce00, A),
    (0x555e640, C),
    (0x248d000, A),
    (0x248d350, A),
    (0x4e33e10, A),
    (0x248d1b0, B),
    (0x248d500, B),
    (0x555e800, B),
    (0x56a20, A),
    (0x248ca90, A),
    (0x248cbe0, A),
    (0x13e340, B),
    (0x94360, D),
    (0x248cd20, C),
];
