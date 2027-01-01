//! Windows x64, ANR SDK 0.2.1, API 1.0. Only the D3D12 entry points we use.
//! Handles are opaque pointer-sized tokens. Unused native fields stay zero.
use windows::{Win32::Graphics::Direct3D12::ID3D12Resource, core::Interface};

pub const VERSION: u32 = 1 << 22;
pub const SR: u32 = 1;
pub const RR: u32 = 2;
pub const FG: u32 = 3;

pub type Version = unsafe extern "C" fn() -> u32;
pub type LastError = unsafe extern "C" fn(usize) -> *const std::ffi::c_char;
pub type Init = unsafe extern "C" fn(&InitDesc, &mut usize) -> i32;
pub type Create = unsafe extern "C" fn(usize, &CreateDesc, &mut usize) -> i32;
pub type Destroy = unsafe extern "C" fn(usize, usize) -> i32;
pub type Eval<T> = unsafe extern "C" fn(usize, usize, usize, &T) -> i32;

#[repr(C)]
#[derive(Default)]
pub struct InitDesc {
    pub size: u32,
    pub next: usize,
    pub version: u32,
    pub backend: u32,
    pub application: u64,
    pub name: usize,
    pub assets: usize,
    pub paths: [usize; 7],
    pub level: u32,
    pub log: [usize; 2],
    pub device: usize,
    pub vk: [usize; 6],
    pub instance_extensions: u32,
    pub extensions: usize,
    pub extension_count: u32,
    pub vk_flags: u32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Default)]
pub struct CreateDesc {
    pub size: u32,
    pub next: usize,
    pub kind: u32,
    pub uploads: usize,
    pub render: [u32; 2],
    pub output: [u32; 2],
    pub quality: u32,
    pub flags: u32,
    pub paths: [usize; 3],
    pub planes: [f32; 2],
    pub format: u32,
    pub transfer: u32,
    pub nits: f32,
    pub max_frames: u32,
    pub no_cuts: u32,
    pub cut_angle: f32,
    pub check_hudless: u32,
    pub model: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Texture {
    kind: u32,
    format: u32,
    handle: usize,
    vk: [u64; 2],
    extent: [u32; 2],
    subresource: [u32; 2],
    state: u32,
    aspect: u32,
    bytes: u64,
}

impl Texture {
    #[cfg(test)]
    pub fn absent(self) -> bool {
        self.kind == 0 && self.handle == 0
    }

    pub fn new(texture: &ID3D12Resource, state: u32) -> Self {
        Self {
            kind: 1,
            handle: texture.as_raw() as usize,
            state,
            ..Self::default()
        }
    }
}

pub type Matrix = [[f32; 4]; 4];

#[repr(C)]
#[derive(Default)]
pub struct Sr {
    pub size: u32,
    pub next: usize,
    pub color: Texture,
    pub depth: Texture,
    pub motion: Texture,
    pub output: Texture,
    pub exposure: Texture,
    pub reactive: Texture,
    pub transparency: Texture,
    pub offsets: [[u32; 2]; 4],
    pub render: [u32; 2],
    pub jitter: [f32; 2],
    pub scale: [f32; 2],
    pub pre_exposure: f32,
    pub exposure_scale: f32,
    pub planes: [f32; 2],
    pub has_projection: u32,
    pub projection: Matrix,
    pub reset: u32,
    pub override_flags: u32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Default)]
pub struct Rr {
    pub size: u32,
    pub next: usize,
    pub base: Sr,
    pub diffuse: Texture,
    pub specular: Texture,
    pub normals: Texture,
    pub roughness: Texture,
    pub distance: Texture,
    pub specular_motion: Texture,
    pub offsets: [[u32; 2]; 5],
    pub packed: u32,
    pub has_view: u32,
    pub view: Matrix,
    pub has_projection: u32,
    pub projection: Matrix,
}

#[repr(C)]
#[derive(Default)]
pub struct Fg {
    pub size: u32,
    pub next: usize,
    pub backbuffer: Texture,
    pub depth: Texture,
    pub motion: Texture,
    pub interpolated: Texture,
    pub hudless: Texture,
    pub ui: Texture,
    pub real: Texture,
    pub disable: Texture,
    pub offsets: [[u32; 2]; 2],
    pub depth_rect: [u32; 4],
    pub motion_rect: [u32; 4],
    pub count: u32,
    pub index: u32,
    pub t: f32,
    pub frame_id: u64,
    pub scale: [f32; 2],
    pub jitter: [f32; 2],
    pub planes: [f32; 2],
    pub transfer: u32,
    pub hdr: u32,
    pub inverted: u32,
    pub infinite: u32,
    pub jittered: u32,
    pub invert_axes: [u32; 2],
    pub reset: u32,
    pub backbuffer_hud: u32,
    pub has_matrices: u32,
    pub to_previous: Matrix,
    pub to_current: Matrix,
    pub has_basis: u32,
    pub axes: [[f32; 3]; 3],
    pub disabled: *mut u32,
}

#[test]
fn windows_x64_api_1_layout() {
    use std::mem::{offset_of, size_of};
    assert_eq!(size_of::<Texture>(), 64);
    assert_eq!(offset_of!(Texture, state), 48);
    assert_eq!(
        (size_of::<InitDesc>(), offset_of!(InitDesc, device)),
        (216, 128)
    );
    assert_eq!(
        (size_of::<CreateDesc>(), offset_of!(CreateDesc, format)),
        (120, 88)
    );
    assert_eq!((size_of::<Sr>(), offset_of!(Sr, reset)), (616, 604));
    assert_eq!((size_of::<Rr>(), offset_of!(Rr, view)), (1200, 1064));
    assert_eq!((size_of::<Fg>(), offset_of!(Fg, frame_id)), (840, 592));
    assert_eq!(offset_of!(Fg, disabled), 832);
}
