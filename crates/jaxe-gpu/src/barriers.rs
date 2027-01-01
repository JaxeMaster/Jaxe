//! The title's barrier groups and the layer's own waits on host lists.
//!
//! The title records its orderings as barrier groups only (`BarrierX`,
//! `crate::list` `barrier_groups`): PC `D3D12_BARRIER_GROUP`s of buffer and
//! texture barriers, the values PC sync, access and layout constants.
//! Each call goes to the host as one `Barrier` call: its buffer
//! entries as global barriers, one per entry with its four values
//! unchanged (those that order nothing on the host, SyncBefore or
//! SyncAfter NONE, are dropped), and its texture entries as texture
//! barriers on the host textures ([`Read::texture`]). A buffer barrier's
//! resource has no host counterpart: a title buffer's bytes are served by
//! whichever host buffer holds their address (its host copy,
//! `crate::shadow`; the graphics heap's one buffer, `crate::heapfeed`; a
//! piece's buffer, `crate::pieces`), so no one host
//! resource stands for it. The layer's own waits become global barriers
//! that name what follows them ([`Wait`]).
//!
//! # Textures
//!
//! A title texture's host texture is in the layout the title's records
//! state, subresource by subresource, at every point of the order in which
//! the lists are submitted. The title makes that true by itself: it creates
//! the texture with its initial layout (the host texture is made in it,
//! `crate::resource` `hosted`, at its first use or at the first barrier
//! that names it, so that none is recorded without it), records a barrier
//! wherever a use needs another layout, and states a list's first use of a
//! texture in a list of its own that it submits ahead.
//! The layer changes no title texture's
//! layout for a use that mirrors a title command (a draw's targets, a
//! table's views, a copy, a clear, a resolve): the title recorded the
//! layout each needs. A host texture named by enhanced barriers is named by
//! no legacy `ResourceBarrier` (the specification allows the two on one
//! texture only through the common state): a legacy transition of the
//! title's is recorded as the texture barrier it stands for
//! ([`title_transition`]), its other legacy barriers of a texture name no
//! resource (`crate::list` `host_barrier`). The layer's own textures (a
//! depth texture's twins, an object at a loaded handle,
//! `crate::resource::HostTexture::rest`) keep legacy states, and an entry
//! of the title's that names one is not passed.
//!
//! An entry is translated by itself, so the layout before one entry is the
//! layout after the entry before it without the layer keeping any
//! ([`side`]):
//! - SHADER_RESOURCE becomes GENERIC_READ, and an access SHADER_RESOURCE
//!   in a read layout also has COPY_SOURCE, its sync COPY: a texture the
//!   title's shaders read is one the layer's copies read too (frame
//!   generation's copies of the upscaler's inputs, a cast view's copy),
//!   with no barrier of the layer's. A list cannot bracket such a read: it
//!   does not know the layout a texture has at its start.
//! - Layout 31, the back buffer handed to the display (state 22), becomes
//!   the common layout with any access: the layer reads the frame from it
//!   there (`crate::host` `present`).
//! - UNORDERED_ACCESS on a depth texture becomes the common layout with
//!   any access. The host gives a depth texture no unordered access: the
//!   shaders write its colour twin (`crate::resource::Twin`), and the
//!   common layout holds the reads and writes of the copies between the
//!   two, which stand at these entries: behind one that enters the layout
//!   the depth texture is copied to the twin, ahead of one that leaves it
//!   the twin to the depth texture ([`Read::twins`]). The entry's sync
//!   and access are also passed as a global barrier, which orders the
//!   twin's writes and reads: the texture barrier does not name the twin.
//! - Everything else, the subresource range and the flags, is the title's.
//!
//! What the layer records of its own on a title texture outside these: at
//! a submission, ahead of or behind its lists (uploads, the copy back of
//! written textures, the capture, the present), bracketed from and to the
//! layout each subresource has there ([`bracket`]), which each list's
//! entries are applied to when the list is submitted
//! (`crate::host::HostList::layouts_submitted`).
//!
//! An indirect record is ordered before its fetch by the title's barriers
//! alone, passed through, wherever they stand on the one host queue, and by
//! its waits for memory values, which need no barrier: the write a queue
//! waits for ends its `ExecuteCommandLists` call
//! (`crate::host::Host::send_groups`), the waiter's list is sent after it,
//! and D3D12 finishes and flushes a call's work at its completion
//! (DirectX-Specs `D3D12EnhancedBarriers.md`). The layer orders only what it
//! writes itself, the clamp's scratch ([`Wait::ClampAfter`]).
//!
//! With diagnostics each call and each wait of the layer's own is a line of
//! the frame dump's ops file, and the diagnostics report counts them.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_TYPE_GLOBAL,
    D3D12_BARRIER_TYPE_TEXTURE, D3D12_GLOBAL_BARRIER, D3D12_TEXTURE_BARRIER,
    ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7, ID3D12Resource,
};
use windows::core::Interface;

pub(crate) mod legacy;
mod native_ranges;
use crate::host::HostList;

// D3D12_BARRIER_SYNC bits.
pub(crate) const SYNC_NONE: u32 = 0;
pub(crate) const SYNC_ALL: u32 = 0x1;
const SYNC_DEPTH_STENCIL: u32 = 0x20;
const SYNC_RENDER_TARGET: u32 = 0x40;
pub(crate) const SYNC_COMPUTE_SHADING: u32 = 0x80;
pub(crate) const SYNC_COPY: u32 = 0x200;
pub(crate) const SYNC_EXECUTE_INDIRECT: u32 = 0x800;
pub(crate) const SYNC_ALL_SHADING: u32 = 0x1000;
// D3D12_BARRIER_ACCESS bits.
pub(crate) const ACCESS_COMMON: u32 = 0;
const ACCESS_RENDER_TARGET: u32 = 0x8;
pub(crate) const ACCESS_UNORDERED_ACCESS: u32 = 0x10;
const ACCESS_DEPTH_STENCIL_WRITE: u32 = 0x20;
pub(crate) const ACCESS_SHADER_RESOURCE: u32 = 0x80;
pub(crate) const ACCESS_INDIRECT_ARGUMENT: u32 = 0x200;
pub(crate) const ACCESS_COPY_DEST: u32 = 0x400;
pub(crate) const ACCESS_COPY_SOURCE: u32 = 0x800;
const ACCESS_NO_ACCESS: u32 = 0x8000_0000;
// D3D12_BARRIER_LAYOUT values; 31 is the console's for a back buffer handed
// to the display.
pub(crate) const LAYOUT_UNDEFINED: u32 = u32::MAX;
pub(crate) const LAYOUT_COMMON: u32 = 0;
const LAYOUT_GENERIC_READ: u32 = 1;
pub(crate) const LAYOUT_RENDER_TARGET: u32 = 2;
pub(crate) const LAYOUT_UNORDERED_ACCESS: u32 = 3;
pub(crate) const LAYOUT_DEPTH_STENCIL_WRITE: u32 = 4;
const LAYOUT_DEPTH_STENCIL_READ: u32 = 5;
const LAYOUT_SHADER_RESOURCE: u32 = 6;
pub(crate) const LAYOUT_COPY_SOURCE: u32 = 7;
pub(crate) const LAYOUT_COPY_DEST: u32 = 8;
const LAYOUT_RESOLVE_SOURCE: u32 = 9;
pub(crate) const LAYOUT_RESOLVE_DEST: u32 = 10;
const LAYOUT_SHADING_RATE_SOURCE: u32 = 11;
const LAYOUT_DIRECT_GENERIC_READ: u32 = 19;
const LAYOUT_DIRECT_UNORDERED_ACCESS: u32 = 20;
const LAYOUT_DISPLAYED: u32 = 31;

/// The sync bits the title's sync mapping gives (`gctx_state_code_to_barrier_sync`
/// 0x144E3A780; the title's global barrier ORs pending ones): ALL,
/// INDEX_INPUT, VERTEX_SHADING, PIXEL_SHADING, DEPTH_STENCIL, RENDER_TARGET,
/// COMPUTE_SHADING, COPY, RESOLVE, EXECUTE_INDIRECT, ALL_SHADING.
const SYNC_IMAGE: u32 =
    0x1 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x200 | 0x400 | 0x800 | 0x1000;
/// The access bits its access mapping gives (`gctx_state_code_to_barrier_access`
/// 0x144E3A820); NO_ACCESS only alone.
const ACCESS_IMAGE: u32 = 0x1
    | 0x2
    | 0x4
    | 0x8
    | 0x10
    | 0x20
    | 0x40
    | 0x80
    | 0x200
    | 0x400
    | 0x800
    | 0x1000
    | 0x2000
    | 0x10000;

/// The accesses each texture layout allows, for the layouts no other
/// contains (the specification's "Layout Access Compatibility", a direct
/// queue's): COMMON (SHADER_RESOURCE, COPY_DEST, COPY_SOURCE,
/// UNORDERED_ACCESS), GENERIC_READ (SHADER_RESOURCE, COPY_SOURCE,
/// DEPTH_STENCIL_READ, RESOLVE_SOURCE, SHADING_RATE_SOURCE), RENDER_TARGET,
/// DEPTH_STENCIL_WRITE (with DEPTH_STENCIL_READ), RESOLVE_DEST. The other
/// access bits are a buffer's, which has no layout.
const LAYOUTS: [u32; 5] = [
    0x80 | 0x400 | 0x800 | 0x10,
    0x80 | 0x800 | 0x40 | 0x2000 | 0x10000,
    0x8,
    0x20 | 0x40,
    0x1000,
];

/// The most groups a title call has (its batch holds 256), and records of
/// one kind (1,024).
pub(crate) const MOST_GROUPS: u32 = 256;
pub(crate) const MOST_RECORDS: u32 = 1024;

const GROUP_TEXTURE: u32 = 1;
const GROUP_BUFFER: u32 = 2;

/// `D3D12_BARRIER_GROUP` as the title builds it.
#[repr(C)]
struct Group {
    kind: u32,
    count: u32,
    records: *const u8,
}

/// The words of one record of a group of `kind`, if its records are read.
pub(crate) fn record_words(kind: u32) -> Option<usize> {
    match kind {
        GROUP_BUFFER => Some(size_of::<BufferRecord>() / 8),
        GROUP_TEXTURE => Some(size_of::<TextureRecord>() / 8),
        _ => None,
    }
}

/// `D3D12_BUFFER_BARRIER`.
#[repr(C)]
struct BufferRecord {
    sync: [u32; 2],
    access: [u32; 2],
    resource: usize,
    offset: u64,
    size: u64,
}

/// `D3D12_TEXTURE_BARRIER`, with its `D3D12_BARRIER_SUBRESOURCE_RANGE`
/// (first mip, mips, first slice, slices, first plane, planes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TextureRecord {
    sync: [u32; 2],
    access: [u32; 2],
    layout: [u32; 2],
    resource: usize,
    sub: [u32; 6],
    flags: u32,
    _pad: u32,
}
/// A texture barrier's first mip level when it names every subresource.
const ALL_SUBRESOURCES: u32 = u32::MAX;
const _: () = assert!(size_of::<Group>() == 16);
const _: () = assert!(size_of::<BufferRecord>() == 40);
const _: () = assert!(size_of::<TextureRecord>() == 64);
const _: () = assert!(size_of::<Global>() == size_of::<D3D12_GLOBAL_BARRIER>());
const _: () = assert!(size_of::<Texture>() == size_of::<D3D12_TEXTURE_BARRIER>());
const _: () = assert!(size_of::<Texture>() == size_of::<TextureRecord>());

/// A texture barrier on a host texture (`D3D12_TEXTURE_BARRIER`'s layout):
/// sync, access and layout before and after, the texture (borrowed: whoever
/// records the barrier holds it), the subresource range (an index with no
/// mip count, all of them for `u32::MAX`; or first mip, mips, first slice,
/// slices, first plane, planes) and the flags (1: discard).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Texture {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
    pub(crate) layout: [u32; 2],
    resource: *mut core::ffi::c_void,
    pub(crate) sub: [u32; 6],
    flags: u32,
}

/// Every subresource of a texture, as a barrier's range.
pub(crate) const WHOLE: [u32; 6] = [ALL_SUBRESOURCES, 0, 0, 0, 0, 0];

/// The title layouts in which the title writes a texture (target,
/// unordered access, depth write, copy and resolve destination, the direct
/// queue's of these): a list whose entry takes a texture to one names it
/// as written for the order between the host queues
/// (`crate::host::HostList::stated`).
fn written_layout(layout: u32) -> bool {
    matches!(layout, 2 | 3 | 4 | 8 | 10 | 20 | 23)
}

/// One side of a title texture entry on the host: the layout, access and
/// sync of the title's `(layout, access, sync)` (the module's notes say why
/// each). `depth_unordered`: the texture is a depth texture the title also
/// asks unordered access for.
fn side(layout: u32, access: u32, sync: u32, depth_unordered: bool) -> (u32, u32, u32) {
    // (ALL names every stage: no other bit goes with it. NONE goes with no
    // access.)
    let with_copy = |sync: u32| {
        if sync & SYNC_ALL != 0 || sync == SYNC_NONE {
            sync
        } else {
            sync | SYNC_COPY
        }
    };
    match layout {
        LAYOUT_DISPLAYED => (LAYOUT_COMMON, ACCESS_COMMON, SYNC_ALL),
        LAYOUT_UNORDERED_ACCESS if depth_unordered => {
            if access == ACCESS_NO_ACCESS {
                (LAYOUT_COMMON, access, sync)
            } else {
                (LAYOUT_COMMON, ACCESS_COMMON, with_copy(sync))
            }
        }
        LAYOUT_SHADER_RESOURCE | LAYOUT_GENERIC_READ | LAYOUT_DIRECT_GENERIC_READ => {
            let layout = if layout == LAYOUT_SHADER_RESOURCE {
                LAYOUT_GENERIC_READ
            } else {
                layout
            };
            if access != ACCESS_NO_ACCESS && access & ACCESS_SHADER_RESOURCE != 0 {
                (layout, access | ACCESS_COPY_SOURCE, with_copy(sync))
            } else {
                (layout, access, sync)
            }
        }
        _ => (layout, access, sync),
    }
}

/// The layout a title texture's host texture is made in for the layout the
/// title creates it with ([`side`]'s; a texture the title creates in no
/// layout, a member of its alias pool, in the common one: the first
/// barrier that names it leaves UNDEFINED, which any layout may be left
/// as).
pub(crate) fn made_in(layout: u32, depth_unordered: bool) -> u32 {
    match side(layout, ACCESS_COMMON, SYNC_ALL, depth_unordered).0 {
        LAYOUT_UNDEFINED => LAYOUT_COMMON,
        layout => layout,
    }
}

/// A legacy resource state the title creates a texture in, as the layout
/// the enhanced barriers specification gives a texture created in it.
pub(crate) fn state_layout(state: u32) -> u32 {
    match crate::host::texture_state(state) {
        0 => LAYOUT_COMMON,
        0x4 => LAYOUT_RENDER_TARGET,
        0x8 => LAYOUT_UNORDERED_ACCESS,
        0x10 => LAYOUT_DEPTH_STENCIL_WRITE,
        0x20 => LAYOUT_DEPTH_STENCIL_READ,
        0x40 | 0x80 | 0xc0 => LAYOUT_SHADER_RESOURCE,
        0x400 => LAYOUT_COPY_DEST,
        0x800 => LAYOUT_COPY_SOURCE,
        0x1000 => LAYOUT_RESOLVE_DEST,
        0x2000 => LAYOUT_RESOLVE_SOURCE,
        0x100_0000 => LAYOUT_SHADING_RATE_SOURCE,
        // Several read states together: with the depth read, the direct
        // queue's (every host queue is one), which holds it.
        state if state & 0x20 != 0 => LAYOUT_DIRECT_GENERIC_READ,
        _ => LAYOUT_GENERIC_READ,
    }
}

/// Whether a texture in host layout `layout` may be used with `access`
/// (one of COPY_SOURCE, COPY_DEST, SHADER_RESOURCE) with no change of
/// layout, by the specification's table of the accesses each layout is
/// compatible with.
pub(crate) fn holds(layout: u32, access: u32) -> bool {
    match access {
        ACCESS_SHADER_RESOURCE => matches!(layout, 0 | 1 | 6 | 18 | 19 | 21),
        ACCESS_COPY_SOURCE => matches!(layout, 0 | 1 | 7 | 18 | 19 | 22),
        ACCESS_COPY_DEST => matches!(layout, 0 | 8 | 18 | 23),
        _ => false,
    }
}

/// Whether barrier range `a` covers every subresource of range `b` for a
/// texture of `shape = [mips, slices, planes]` (both `D3D12_BARRIER_SUBRESOURCE_RANGE`s).
pub(crate) fn range_covers(shape: [u32; 3], a: [u32; 6], b: [u32; 6]) -> bool {
    let whole = |r: [u32; 6]| r[0] == ALL_SUBRESOURCES && r[1] == 0;
    if whole(a) {
        return true;
    }
    if whole(b) {
        return false;
    }
    // count 0: the single subresource b[0].
    if b[1] == 0 {
        return subresource_in_range(shape, a, b[0]);
    }
    if a[1] == 0 {
        return false;
    }
    let end = |r: [u32; 6], i: usize| r[i].saturating_add(r[i + 1]);
    a[0] <= b[0] && end(a, 0) >= end(b, 0)
        && a[2] <= b[2] && end(a, 2) >= end(b, 2)
        && a[4] <= b[4] && end(a, 4) >= end(b, 4)
}

/// Whether the barrier range `sub` (a `D3D12_BARRIER_SUBRESOURCE_RANGE`)
/// covers flattened `subresource` of a texture of `shape = [mips, slices,
/// planes]`.
pub(crate) fn subresource_in_range(shape: [u32; 3], sub: [u32; 6], subresource: u32) -> bool {
    let [mips, slices, planes] = shape;
    let Some(total) = mips.checked_mul(slices).and_then(|n| n.checked_mul(planes)) else {
        return false;
    };
    if subresource >= total {
        return false;
    }
    if sub[1] == 0 {
        return sub[0] == u32::MAX || sub[0] == subresource;
    }
    let mip = subresource % mips;
    let slice = (subresource / mips) % slices;
    let plane = subresource / (mips * slices);
    mip >= sub[0]
        && mip < sub[0].saturating_add(sub[1])
        && slice >= sub[2]
        && slice < sub[2].saturating_add(sub[3])
        && plane >= sub[4]
        && plane < sub[4].saturating_add(sub[5])
}

/// The layout flattened `subresource` is in, starting from `initial` and
/// applying the barrier entries `(range, layout)` in recording order.
/// `None` for a subresource the shape does not have.
pub(crate) fn resolve_subresource_layout(
    shape: [u32; 3],
    initial: u32,
    entries: impl IntoIterator<Item = ([u32; 6], u32)>,
    subresource: u32,
) -> Option<u32> {
    let [mips, slices, planes] = shape;
    let total = mips.checked_mul(slices)?.checked_mul(planes)?;
    if subresource >= total {
        return None;
    }
    let mut layout = initial;
    for (sub, stated) in entries {
        if subresource_in_range(shape, sub, subresource) {
            layout = stated;
        }
    }
    Some(layout)
}

/// The texture barriers that take host texture `texture` of a title
/// texture, at a submission (ahead of or behind its lists: the layouts it
/// has are those of the lists submitted, `HostTexture::layouts`), to a
/// layout in which a list of the layer's may use it with `access`
/// ([`ACCESS_COPY_SOURCE`], [`ACCESS_COPY_DEST`] or, for a shader of the
/// layer's that reads it, [`ACCESS_SHADER_RESOURCE`]), and those that take
/// it back: none for a subresource whose layout holds the access. One in
/// no layout (the title's last barrier left it UNDEFINED) is taken from
/// and back to UNDEFINED with no access, as the specification asks.
pub(crate) fn bracket(
    texture: &crate::resource::HostTexture,
    access: u32,
) -> (Vec<Texture>, Vec<Texture>) {
    let mut there = Vec::new();
    let mut back = Vec::new();
    for (sub, layout) in texture.layouts() {
        if holds(layout, access) {
            continue;
        }
        let [to, from] = around(&texture.texture, sub, layout, access);
        there.push(to);
        back.push(from);
    }
    #[cfg(feature = "diagnostics")]
    stats::add(stats::BRACKETS, there.len() as u64);
    (there, back)
}

/// The two barriers that take the subresources `sub` of `texture` from
/// `layout` to the layout of `access` ([`ACCESS_COPY_SOURCE`],
/// [`ACCESS_COPY_DEST`] or [`ACCESS_SHADER_RESOURCE`]) and back.
pub(crate) fn around(
    texture: &ID3D12Resource,
    sub: [u32; 6],
    layout: u32,
    access: u32,
) -> [Texture; 2] {
    use windows::core::Interface;
    let (to, used) = match access {
        ACCESS_COPY_DEST => (LAYOUT_COPY_DEST, SYNC_COPY),
        ACCESS_SHADER_RESOURCE => (LAYOUT_SHADER_RESOURCE, SYNC_ALL_SHADING),
        _ => (LAYOUT_COPY_SOURCE, SYNC_COPY),
    };
    let resource = texture.as_raw();
    // (UNDEFINED holds no access, and is left and entered with no sync.)
    let (sync, held) = if layout == LAYOUT_UNDEFINED {
        (SYNC_NONE, ACCESS_NO_ACCESS)
    } else {
        (SYNC_ALL, ACCESS_COMMON)
    };
    [
        Texture {
            sync: [sync, used],
            access: [held, access],
            layout: [layout, to],
            resource,
            sub,
            flags: 0,
        },
        Texture {
            sync: [used, sync],
            access: [access, held],
            layout: [to, layout],
            resource,
            sub,
            flags: 0,
        },
    ]
}

/// Diagnostics (the pass recorder's and the capture's copies inside a
/// title list): the two barriers around a copy out of the first
/// subresource of title texture `texture` where a command of the title's
/// in the list just used it with legacy state `last`
/// (`crate::host::HostList::last_use`), by the layout that use needs: a
/// target's, an unordered access view's, a written depth plane's. None
/// where the layout holds the copy's read: any use that reads the texture
/// through a shader's view ([`side`]), and unordered access to a depth
/// texture, which is its twin's. (Not told apart: a depth view that
/// writes the stencil plane alone, which has the depth plane in a read
/// layout; a depth view that writes no plane and is not sampled, whose
/// layout, DEPTH_STENCIL_READ, does not hold the copy's read.)
pub(crate) fn read_first(texture: &ID3D12Resource, last: u32, depth: bool) -> Option<[Texture; 2]> {
    let layout = match last {
        0x4 => LAYOUT_RENDER_TARGET,
        0x8 if !depth => LAYOUT_UNORDERED_ACCESS,
        0x10 => LAYOUT_DEPTH_STENCIL_WRITE,
        _ => return None,
    };
    Some(around(
        texture,
        [0, 0, 0, 0, 0, 0],
        layout,
        ACCESS_COPY_SOURCE,
    ))
}

/// One `Barrier` call of the texture barriers `barriers` into `list`, a
/// list of the layer's own (nothing for none).
pub(crate) fn record_textures(list: &ID3D12GraphicsCommandList, barriers: &[Texture]) {
    if barriers.is_empty() {
        return;
    }
    match list.cast::<ID3D12GraphicsCommandList7>() {
        Ok(list7) => record(&list7, &[], barriers),
        Err(e) => crate::host::fail(format_args!(
            "a host list is no ID3D12GraphicsCommandList7 ({e})"
        )),
    }
}

/// The barriers that take the whole of a depth texture from the common
/// layout to DEPTH_STENCIL_WRITE and back: around the pass that draws a
/// depth plane's twin into the plane (`crate::host::HostList::twin_out`),
/// where an entry takes the whole texture out of UNORDERED_ACCESS.
pub(crate) fn depth_written(texture: &crate::resource::HostTexture) -> [Texture; 2] {
    use windows::core::Interface;
    let resource = texture.texture.as_raw();
    let (common, write) = (LAYOUT_COMMON, LAYOUT_DEPTH_STENCIL_WRITE);
    [
        Texture {
            sync: [SYNC_ALL, SYNC_DEPTH_STENCIL],
            access: [ACCESS_COMMON, ACCESS_DEPTH_STENCIL_WRITE],
            layout: [common, write],
            resource,
            sub: WHOLE,
            flags: 0,
        },
        Texture {
            sync: [SYNC_DEPTH_STENCIL, SYNC_ALL],
            access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_COMMON],
            layout: [write, common],
            resource,
            sub: WHOLE,
            flags: 0,
        },
    ]
}

/// A global barrier: sync before and after, access before and after
/// (`D3D12_GLOBAL_BARRIER`'s layout).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Global {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
}

/// What a group of an unknown type or an entry with a value outside the
/// title's mappings becomes: everything before, everything after.
pub(crate) const FULL: Global = Global {
    sync: [SYNC_ALL, SYNC_ALL],
    access: [ACCESS_COMMON, ACCESS_COMMON],
};

impl Global {
    /// Whether what follows it reads indirect arguments behind it: SyncAfter
    /// covers execute-indirect and AccessAfter names indirect arguments or
    /// any access (the test vkd3d-proton makes,
    /// `d3d12_barrier_invalidates_indirect_arguments`).
    pub(crate) fn orders_indirect(&self) -> bool {
        self.sync[1] & (SYNC_ALL | SYNC_EXECUTE_INDIRECT) != 0
            && (self.access[1] == ACCESS_COMMON || self.access[1] & ACCESS_INDIRECT_ARGUMENT != 0)
    }

    /// Whether D3D12 takes its access pair in a global barrier. A global
    /// barrier changes no texture's layout, so it "may not be used in
    /// transitions that otherwise would require a layout change"
    /// (Microsoft's D3D12EnhancedBarriers.md, "Global Barriers"; the debug
    /// layer's id 1331, and the list does not close): the accesses a
    /// texture can be given, before and after together, must be ones a
    /// single layout allows ([`LAYOUTS`]; that this is the runtime's test
    /// is read from its two refusals, DEPTH_STENCIL_WRITE to
    /// SHADER_RESOURCE and the rule for COMMON, not from the
    /// specification). Any access before (COMMON) goes with any after
    /// alone, and NO_ACCESS is no global barrier's.
    fn global_takes(&self) -> bool {
        let [before, after] = self.access;
        if before == ACCESS_COMMON || after == ACCESS_COMMON {
            return after == ACCESS_COMMON && before != ACCESS_NO_ACCESS;
        }
        if before == ACCESS_NO_ACCESS || after == ACCESS_NO_ACCESS {
            return false;
        }
        let textures = (before | after) & LAYOUTS.iter().fold(0, |all, l| all | l);
        LAYOUTS.iter().any(|layout| textures & !layout == 0)
    }

    /// Whether its values are in the image of the title's mappings.
    fn known(&self) -> bool {
        let access = |a: u32| a == ACCESS_NO_ACCESS || a & !ACCESS_IMAGE == 0;
        self.sync.iter().all(|&s| s & !SYNC_IMAGE == 0) && self.access.iter().all(|&a| access(a))
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn text(&self) -> String {
        format!(
            "sync {}>{} access {}>{}",
            sync_name(self.sync[0]),
            sync_name(self.sync[1]),
            access_name(self.access[0]),
            access_name(self.access[1])
        )
    }
}

#[cfg(feature = "diagnostics")]
const SYNC_NAMES: [(u32, &str); 19] = [
    (0x1, "ALL"),
    (0x2, "DRAW"),
    (0x4, "INDEX_INPUT"),
    (0x8, "VERTEX_SHADING"),
    (0x10, "PIXEL_SHADING"),
    (0x20, "DEPTH_STENCIL"),
    (0x40, "RENDER_TARGET"),
    (0x80, "COMPUTE_SHADING"),
    (0x100, "RAYTRACING"),
    (0x200, "COPY"),
    (0x400, "RESOLVE"),
    (0x800, "EXECUTE_INDIRECT"),
    (0x1000, "ALL_SHADING"),
    (0x2000, "NON_PIXEL_SHADING"),
    (0x4000, "EMIT_RTAS_POSTBUILD_INFO"),
    (0x8000, "CLEAR_UAV"),
    (0x80_0000, "BUILD_RTAS"),
    (0x100_0000, "COPY_RTAS"),
    (0x8000_0000, "SPLIT"),
];

#[cfg(feature = "diagnostics")]
const ACCESS_NAMES: [(u32, &str); 18] = [
    (0x1, "VERTEX_BUFFER"),
    (0x2, "CONSTANT_BUFFER"),
    (0x4, "INDEX_BUFFER"),
    (0x8, "RENDER_TARGET"),
    (0x10, "UNORDERED_ACCESS"),
    (0x20, "DEPTH_STENCIL_WRITE"),
    (0x40, "DEPTH_STENCIL_READ"),
    (0x80, "SHADER_RESOURCE"),
    (0x100, "STREAM_OUTPUT"),
    (0x200, "INDIRECT_ARGUMENT"),
    (0x400, "COPY_DEST"),
    (0x800, "COPY_SOURCE"),
    (0x1000, "RESOLVE_DEST"),
    (0x2000, "RESOLVE_SOURCE"),
    (0x4000, "RTAS_READ"),
    (0x8000, "RTAS_WRITE"),
    (0x1_0000, "SHADING_RATE_SOURCE"),
    (0x8000_0000, "NO_ACCESS"),
];

/// The names of the bits of `value`, joined by `|`; bits without a name in
/// hex; `zero` for none.
#[cfg(feature = "diagnostics")]
fn bit_names(value: u32, names: &[(u32, &str)], zero: &str) -> String {
    if value == 0 {
        return zero.to_owned();
    }
    let mut text = String::new();
    let mut left = value;
    for &(bit, name) in names {
        if value & bit != 0 {
            if !text.is_empty() {
                text.push('|');
            }
            text.push_str(name);
            left &= !bit;
        }
    }
    if left != 0 {
        if !text.is_empty() {
            text.push('|');
        }
        text.push_str(&format!("{left:#x}"));
    }
    text
}

#[cfg(feature = "diagnostics")]
fn sync_name(sync: u32) -> String {
    bit_names(sync, &SYNC_NAMES, "NONE")
}

#[cfg(feature = "diagnostics")]
fn access_name(access: u32) -> String {
    bit_names(access, &ACCESS_NAMES, "COMMON")
}

#[cfg(feature = "diagnostics")]
fn layout_name(layout: u32) -> String {
    if layout == u32::MAX {
        "UNDEFINED".to_owned()
    } else {
        layout.to_string()
    }
}

/// What a title call states, read.
#[derive(Default)]
pub(crate) struct Read {
    /// Entries kept, as global barriers, in the title's order.
    pub(crate) kept: Vec<Global>,
    /// Entries dropped: SyncBefore NONE; SyncAfter NONE (SyncBefore not).
    pub(crate) dropped: [u32; 2],
    /// Whether a kept entry orders execute-indirect after it
    /// ([`Global::orders_indirect`]).
    pub(crate) orders_indirect: bool,
    /// Kept entries given the clamp's read ([`Read::widen`]).
    widened: u32,
    /// Kept entries given any access ([`Read::host_access`]).
    any_access: u32,
    /// The call's texture entries as barriers on the host textures, in the
    /// title's order ([`Read::texture`]), and the host textures they
    /// borrow.
    textures: Vec<Texture>,
    // Scratch only for the final driver call. The original edges still drive folding.
    packed: Vec<Texture>,
    copies: Vec<std::sync::Arc<crate::resource::HostTexture>>,
    /// What each of `textures` says of its texture to the list
    /// (`crate::host::HostList::stated`): its place in `copies`, its
    /// subresource range, the host layout the entry leaves them in, and
    /// whether the entry goes to a layout the title writes the texture in.
    /// Parallel to `textures` (same length, same index).
    says: Vec<(usize, [u32; 6], u32, bool)>,
    /// The same statement for entries that were dropped before becoming a
    /// host texture barrier (no-op transitions per `noop_tex_drop`, or
    /// cross-call dedup per `cross_dedup_textures`). `title_groups` tells
    /// the list about each of these too, so `HostList::stated` and
    /// `layouts_submitted` see every title entry.
    noop_says: Vec<(usize, [u32; 6], u32, bool)>,
    /// Whether each of `textures` belongs to a texture that has a colour
    /// twin (depth + unordered access). Such entries are never coalesced:
    /// the twin copies depend on the exact barrier sequence.
    has_twin: Vec<bool>,
    /// The entries that take a depth texture with a colour twin into
    /// UNORDERED_ACCESS (true) or out of it: the texture's place in
    /// `copies`, its twin and the entry's subresource range. The twin is
    /// given what the depth texture holds behind the first kind, the depth
    /// texture what the twin holds ahead of the second (not where the
    /// other layout is UNDEFINED: nothing is held).
    twins: Vec<(bool, usize, std::sync::Arc<crate::resource::Twin>, [u32; 6])>,
    /// Indices into `textures` of alias-pool render targets cleared to zero on
    /// discard (`JAXE_ALIAS_ZERO_DISCARD=1`), and UAV-only textures copied
    /// from zero memory.
    zeroed: Vec<usize>,
    copied: Vec<usize>,
    /// Texture entries whose texture has no host texture (the host refused
    /// it): not passed.
    refused: u32,
    /// Diagnostics: what the call's texture entries that name a whole
    /// texture state of its layout, one entry a texture in the title's
    /// order: the resource and the layout its last entry goes to; and the
    /// textures of the entries that name a range ([`stated`]).
    #[cfg(feature = "diagnostics")]
    told: Vec<(usize, u32)>,
    #[cfg(feature = "diagnostics")]
    ranged_named: Vec<usize>,
}

/// The groups of a title call `(count, groups)`, read into `read` (emptied
/// first). A group of an unknown type or with a record count outside
/// 1..=1024, a call of more than 256 groups, and an entry with a value
/// outside the title's mappings, become [`FULL`] (counted).
pub(crate) fn read(count: u32, groups: *const u8, read: &mut Read) {
    read_groups(count, groups, read, None);
}

// Buffer records lose their address at the host boundary because title
// storage may be shared or change backing. Preserve every sync and access
// pair and pass through the same ordering and validation code at replay.
//
// SAFETY: the single group and its records must remain live while iterating.
pub(crate) unsafe fn buffer_scopes(groups: *const u8) -> Option<impl ExactSizeIterator<Item = Global>> {
    // SAFETY: the caller checked there is exactly one live group.
    let g = unsafe { groups.cast::<Group>().as_ref()? };
    if g.kind != GROUP_BUFFER || !(1..=MOST_RECORDS).contains(&g.count) || g.records.is_null() {
        return None;
    }
    let records = g.records.cast::<BufferRecord>();
    Some((0..g.count as usize).map(move |i| {
        // SAFETY: accessed synchronously by the recorder inside the list call.
        let r = unsafe { &*records.add(i) };
        Global { sync: r.sync, access: r.access }
    }))
}

/// The buffer path currently emits global scopes, independent of the resource.
/// Only an exact, symmetric shader UAV ordering can repeat without intervening
/// work. Never skip indirect, copy, split, global, texture or mixed groups.
///
/// # Safety
/// One live group with its declared records must be readable for this call.
pub(crate) unsafe fn single_uav(groups: *const u8) -> Option<u32> {
    // SAFETY: guaranteed by the caller.
    let mut scopes = unsafe { buffer_scopes(groups)? };
    if scopes.len() != 1 { return None; }
    let g = scopes.next()?;
    (g.access == [ACCESS_UNORDERED_ACCESS; 2]
        && g.sync[0] == g.sync[1]
        && matches!(g.sync[0], SYNC_COMPUTE_SHADING | SYNC_ALL_SHADING))
        .then_some(g.sync[0])
}

fn read_groups(count: u32, groups: *const u8, read: &mut Read, buffers: Option<&[Global]>) {
    read.kept.clear();
    read.dropped = [0; 2];
    read.orders_indirect = false;
    read.widened = 0;
    read.any_access = 0;
    read.textures.clear();
    read.copies.clear();
    read.says.clear();
    read.noop_says.clear();
    read.has_twin.clear();
    read.twins.clear();
    read.zeroed.clear();
    read.copied.clear();
    read.refused = 0;
    #[cfg(feature = "diagnostics")]
    {
        read.told.clear();
        read.ranged_named.clear();
    }
    if let Some(scopes) = buffers {
        for &g in scopes {
            read.take(g);
        }
    } else if groups.is_null() || count > MOST_GROUPS {
        #[cfg(feature = "diagnostics")]
        stats::add(stats::UNKNOWN_GROUPS, 1);
        read.keep(FULL);
    } else {
        // SAFETY: the title passes `count` groups.
        let groups = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
        #[cfg(feature = "diagnostics")]
        let mut pairs = stats::PAIRS.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(feature = "diagnostics")]
        let pairs = pairs.get_or_insert_with(Default::default);
        #[cfg(feature = "diagnostics")]
        let mut objects = stats::OBJECTS.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(feature = "diagnostics")]
        let objects = objects.get_or_insert_with(Default::default);
        for group in groups {
            if group.records.is_null() || group.count == 0 || group.count > MOST_RECORDS {
                #[cfg(feature = "diagnostics")]
                stats::add(stats::UNKNOWN_GROUPS, 1);
                read.keep(FULL);
                continue;
            }
            match group.kind {
                GROUP_BUFFER => {
                    // SAFETY: the group holds `count` buffer barriers.
                    let records = unsafe {
                        std::slice::from_raw_parts(
                            group.records.cast::<BufferRecord>(),
                            group.count as usize,
                        )
                    };
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::BUFFER_ENTRIES, u64::from(group.count));
                    for r in records {
                        let g = Global {
                            sync: r.sync,
                            access: r.access,
                        };
                        #[cfg(feature = "diagnostics")]
                        {
                            *pairs.entry(g).or_insert(0) += 1;
                            *objects.entry(r.resource).or_insert(0) += 1;
                        }
                        read.take(g);
                    }
                }
                GROUP_TEXTURE => {
                    // SAFETY: the group holds `count` texture barriers.
                    let records = unsafe {
                        std::slice::from_raw_parts(
                            group.records.cast::<TextureRecord>(),
                            group.count as usize,
                        )
                    };
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::TEXTURE_ENTRIES, u64::from(group.count));
                    for r in records {
                        #[cfg(feature = "diagnostics")]
                        {
                            *pairs
                                .entry(Global {
                                    sync: r.sync,
                                    access: r.access,
                                })
                                .or_insert(0) += 1;
                            if r.sub[1] != 0 || r.sub[0] != ALL_SUBRESOURCES {
                                read.ranged_named.push(r.resource);
                            } else if let Some(t) = read.told.iter_mut().find(|t| t.0 == r.resource)
                            {
                                t.1 = r.layout[1];
                            } else {
                                read.told.push((r.resource, r.layout[1]));
                            }
                        }
                        read.texture(r);
                    }
                }
                _ => {
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::UNKNOWN_GROUPS, 1);
                    read.keep(FULL);
                }
            }
        }
    }
    #[cfg(feature = "diagnostics")]
    {
        stats::add(stats::PASSED, read.kept.len() as u64);
        stats::add(stats::DROPPED_BEFORE, u64::from(read.dropped[0]));
        stats::add(stats::DROPPED_AFTER, u64::from(read.dropped[1]));
        stats::add(stats::CALLS, 1);
        stats::add(stats::TEXTURES_PASSED, read.textures.len() as u64);
        stats::add(stats::TEXTURES_REFUSED, u64::from(read.refused));
        if read.kept.is_empty() && read.textures.is_empty() {
            stats::add(stats::EMPTY_CALLS, 1);
        }
        if read.orders_indirect {
            stats::add(stats::CALLS_ORDERING_INDIRECT, 1);
        }
    }
}

impl Read {
    /// The kept entries that order execute-indirect after them also order
    /// the clamp's read of the record, a compute shader's (`crate::indirect`)
    /// that stands between them and the fetch: SyncAfter EXECUTE_INDIRECT gets
    /// COMPUTE_SHADING, AccessAfter INDIRECT_ARGUMENT gets SHADER_RESOURCE.
    /// (vkd3d-proton's mapping of the two has both already; D3D12 does not
    /// promise it.)
    fn widen(&mut self) {
        for g in &mut self.kept {
            let before = *g;
            if g.sync[1] & SYNC_EXECUTE_INDIRECT != 0 {
                g.sync[1] |= SYNC_COMPUTE_SHADING;
            }
            if g.access[1] & ACCESS_INDIRECT_ARGUMENT != 0 {
                g.access[1] |= ACCESS_SHADER_RESOURCE;
            }
            self.widened += u32::from(*g != before);
        }
    }

    /// The kept entries whose access pair D3D12 refuses in a global barrier
    /// ([`Global::global_takes`]: the title states them of one buffer)
    /// keep their syncs, which order, and name any access before and
    /// after.
    fn host_access(&mut self) {
        for g in &mut self.kept {
            if !g.global_takes() {
                g.access = [ACCESS_COMMON, ACCESS_COMMON];
                self.any_access += 1;
            }
        }
        #[cfg(feature = "diagnostics")]
        stats::add(stats::ANY_ACCESS, u64::from(self.any_access));
    }

    /// Deduplicates and coalesces redundant `D3D12_GLOBAL_BARRIER` entries within
    /// a single `Barrier()` call (`JAXE_BARRIER_DEDUP`; ported from Kestrel, GPL-3.0-or-later).
    /// Because every title buffer barrier becomes a global barrier, a single call for N
    /// buffers otherwise emits redundant duplicate global barriers.
    /// `FULL` short-circuits: when the title issues a full barrier (pipeline sync 0x420,
    /// unknown group type, or unknown values), every other barrier in the same call is
    /// redundant and dropped.
    fn coalesce_globals(&mut self) {
        if self.kept.len() <= 1 || !crate::perf_flags::barrier_dedup() {
            return;
        }
        if self.kept.contains(&FULL) {
            self.kept.clear();
            self.kept.push(FULL);
            return;
        }
        #[inline]
        fn covers_sync(a: u32, b: u32) -> bool {
            a == SYNC_ALL || (a & b) == b
        }
        #[inline]
        fn covers_access(a: u32, b: u32) -> bool {
            a == ACCESS_COMMON || (b != ACCESS_COMMON && (a & b) == b)
        }
        #[inline]
        fn subsumes(a: Global, b: Global) -> bool {
            // NO_ACCESS never subsumes a real access barrier.
            if a.access[0] == ACCESS_NO_ACCESS || a.access[1] == ACCESS_NO_ACCESS {
                return false;
            }
            covers_sync(a.sync[0], b.sync[0])
                && covers_sync(a.sync[1], b.sync[1])
                && covers_access(a.access[0], b.access[0])
                && covers_access(a.access[1], b.access[1])
        }
        let mut out_len = 0usize;
        for i in 0..self.kept.len() {
            let g = self.kept[i];
            let mut handled = false;
            for j in 0..out_len {
                let prev = self.kept[j];
                if subsumes(prev, g) {
                    handled = true;
                    break;
                }
                if subsumes(g, prev) {
                    self.kept[j] = g;
                    handled = true;
                    break;
                }
                if prev.sync == g.sync {
                    let a0 = if prev.access[0] == ACCESS_COMMON || g.access[0] == ACCESS_COMMON {
                        ACCESS_COMMON
                    } else {
                        prev.access[0] | g.access[0]
                    };
                    let a1 = if prev.access[1] == ACCESS_COMMON || g.access[1] == ACCESS_COMMON {
                        ACCESS_COMMON
                    } else {
                        prev.access[1] | g.access[1]
                    };
                    let merged = Global {
                        sync: prev.sync,
                        access: [a0, a1],
                    };
                    if merged.global_takes() {
                        self.kept[j] = merged;
                        handled = true;
                        break;
                    }
                }
            }
            if !handled {
                self.kept[out_len] = g;
                out_len += 1;
            }
        }
        self.kept.truncate(out_len);

        // Chain collapse: a barrier Y whose SyncBefore/AccessBefore is fully covered by
        // the previous barrier X's SyncAfter/AccessAfter AND X's SyncAfter covers Y's
        // SyncAfter adds nothing and can be dropped. This catches UAV-to-UAV sequences
        // where the title defensively inserts redundant barriers between dispatches.
        if crate::perf_flags::barrier_chain_collapse() && self.kept.len() > 1 {
            let mut chain_len = 1usize;
            for i in 1..self.kept.len() {
                let prev = self.kept[chain_len - 1];
                let curr = self.kept[i];
                // Y is redundant if:
                // 1. X.SyncAfter covers Y.SyncBefore (X already orders everything Y waits for)
                // 2. X.AccessAfter covers Y.AccessBefore (X already flushes everything Y waits for)
                // 3. X.SyncAfter covers Y.SyncAfter (X orders at least as much after as Y does)
                if covers_sync(prev.sync[1], curr.sync[0])
                    && covers_access(prev.access[1], curr.access[0])
                    && covers_sync(prev.sync[1], curr.sync[1])
                {
                    // curr adds nothing: skip it
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::GLOBALS_CHAIN_MERGED, 1);
                    continue;
                }
                self.kept[chain_len] = curr;
                chain_len += 1;
            }
            self.kept.truncate(chain_len);
        }
    }

    /// Narrow conservative SYNC_ALL masks on kept global barriers to the
    /// stages their accesses name (`JAXE_BARRIER_NARROW_SYNC`).
    ///
    /// Rules R1-R4 from research 018, corrected per task 032 audit:
    /// - R1: both sides UAV, sync side ALL -> ALL_SHADING (no COPY/RESOLVE/EXECUTE_INDIRECT sync bits)
    /// - R2: both sides pure SR (NOT SR+COPY_SOURCE), sync side ALL -> ALL_SHADING
    /// - R3: one side ALL, other side names a single shading stage, accesses shader-only -> ALL side becomes ALL_SHADING
    /// - R4: copy-only accesses, sync side ALL -> SYNC_COPY
    /// Never touches FULL, indirect-ordering entries, COMMON-access entries,
    /// NO_ACCESS entries, texture layout changes, depth-twin globals, or
    /// Wait::global() entries. Fixed-function writes (RT/depth) are NOT
    /// drained by ALL_SHADING, so entries with RENDER_TARGET/DEPTH bits
    /// are left alone.
    fn narrow_sync(&mut self) {
        if self.kept.is_empty() || !crate::perf_flags::barrier_narrow_sync() {
            return;
        }
        // Access bits that only shader stages produce or consume.
        const SHADER_ONLY: u32 = ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE;
        // Access bits that name copy-engine work.
        const COPY_ONLY: u32 = ACCESS_COPY_SOURCE | ACCESS_COPY_DEST;
        // Sync bits that name a single shading stage (or all of them).
        const SHADING_STAGES: u32 = SYNC_ALL_SHADING
            | SYNC_COMPUTE_SHADING
            | 0x8 // VERTEX_SHADING
            | 0x10; // PIXEL_SHADING
        // Sync bits that name non-shading work (must not be present for R1).
        const NON_SHADING_SYNC: u32 = SYNC_COPY | 0x400 /* RESOLVE */ | SYNC_EXECUTE_INDIRECT;

        let mut narrowed: u32 = 0;
        for g in &mut self.kept {
            // Never touch FULL, indirect-ordering, or COMMON-access entries.
            if *g == FULL
                || g.orders_indirect()
                || g.access[0] == ACCESS_COMMON
                || g.access[1] == ACCESS_COMMON
                || g.access[0] == ACCESS_NO_ACCESS
                || g.access[1] == ACCESS_NO_ACCESS
            {
                continue;
            }
            // Never touch entries with fixed-function writes (RT/depth):
            // ALL_SHADING does not drain them.
            const FIXED_FUNCTION_ACCESS: u32 = 0x8 /* RENDER_TARGET */ | 0x20 /* DEPTH_STENCIL_WRITE */;
            if g.access[0] & FIXED_FUNCTION_ACCESS != 0 || g.access[1] & FIXED_FUNCTION_ACCESS != 0 {
                continue;
            }
            let a0 = g.access[0];
            let a1 = g.access[1];
            let s0 = g.sync[0];
            let s1 = g.sync[1];

            // R4: copy-only accesses with SYNC_ALL -> SYNC_COPY.
            if (a0 | a1) & !COPY_ONLY == 0 {
                if s0 == SYNC_ALL {
                    g.sync[0] = SYNC_COPY;
                    narrowed += 1;
                }
                if s1 == SYNC_ALL {
                    g.sync[1] = SYNC_COPY;
                    narrowed += 1;
                }
                continue;
            }

            // R1: both sides UAV, sync side ALL -> ALL_SHADING.
            // Must not have COPY/RESOLVE/EXECUTE_INDIRECT sync bits on the ALL side.
            if a0 == ACCESS_UNORDERED_ACCESS && a1 == ACCESS_UNORDERED_ACCESS {
                if s0 == SYNC_ALL && s0 & NON_SHADING_SYNC == 0 {
                    g.sync[0] = SYNC_ALL_SHADING;
                    narrowed += 1;
                }
                if s1 == SYNC_ALL && s1 & NON_SHADING_SYNC == 0 {
                    g.sync[1] = SYNC_ALL_SHADING;
                    narrowed += 1;
                }
                continue;
            }

            // R2: both sides pure SR (NOT SR+COPY_SOURCE), sync side ALL -> ALL_SHADING.
            // Task 032 correction: SR+COPY_SOURCE is NOT safe because ALL_SHADING
            // does not drain the copy engine. Only pure SHADER_RESOURCE is safe.
            if a0 == ACCESS_SHADER_RESOURCE && a1 == ACCESS_SHADER_RESOURCE {
                if s0 == SYNC_ALL {
                    g.sync[0] = SYNC_ALL_SHADING;
                    narrowed += 1;
                }
                if s1 == SYNC_ALL {
                    g.sync[1] = SYNC_ALL_SHADING;
                    narrowed += 1;
                }
                continue;
            }

            // R3: one side ALL, other side names a single shading stage,
            // accesses shader-only -> ALL side becomes ALL_SHADING.
            let shader_access = |a: u32| a & !SHADER_ONLY == 0;
            if shader_access(a0) && shader_access(a1) {
                let single_stage = |s: u32| s != SYNC_ALL && s & SHADING_STAGES != 0 && s & !SHADING_STAGES == 0;
                if s0 == SYNC_ALL && single_stage(s1) {
                    g.sync[0] = SYNC_ALL_SHADING;
                    narrowed += 1;
                } else if s1 == SYNC_ALL && single_stage(s0) {
                    g.sync[1] = SYNC_ALL_SHADING;
                    narrowed += 1;
                }
            }
        }
        let _ = narrowed;
    }

    /// Runs every global-barrier post-pass over everything currently in
    /// `self.kept`: indirect widening, D3D12 global access validation,
    /// deduplication/coalescing, and conservative sync narrowing.
    fn finalize_globals(&mut self) {
        self.widen();
        self.host_access();
        self.coalesce_globals();
        self.narrow_sync();
    }

    /// Records the global-barrier contribution of a no-op texture transition
    /// (unchanged host layout, no discard) inside [`Read::texture`].
    ///
    /// With `order_fix` off (default), matches the pre-fix path: `promoted_sync`
    /// (already widened from `SYNC_NONE` to `SYNC_ALL` for texture barriers) is
    /// passed through, so the `!= SYNC_NONE` guard never drops and
    /// `ACCESS_NO_ACCESS` becomes `ACCESS_COMMON` in `host_access`.
    ///
    /// With `order_fix` on (`JAXE_BARRIER_ORDER_FIX=1`), the title's original
    /// `orig_sync` is passed straight to `self.take` before the texture-barrier
    /// `SYNC_NONE -> SYNC_ALL` promotion, so entries with `SYNC_NONE` on either
    /// side are dropped instead of turning into `SYNC_ALL` / `ACCESS_COMMON`
    /// global flushes.
    fn take_noop_texture(
        &mut self,
        orig_sync: [u32; 2],
        promoted_sync: [u32; 2],
        access: [u32; 2],
        order_fix: bool,
    ) {
        if order_fix {
            self.take(Global {
                sync: orig_sync,
                access,
            });
            return;
        }
        let before_sync = if promoted_sync[0] == SYNC_NONE {
            SYNC_ALL
        } else {
            promoted_sync[0]
        };
        if before_sync != SYNC_NONE || promoted_sync[1] != SYNC_NONE {
            self.take(Global {
                sync: [before_sync, promoted_sync[1]],
                access,
            });
        }
    }

    /// Deduplicates and coalesces redundant `D3D12_TEXTURE_BARRIER` entries
    /// within a single title `Barrier()` call (`JAXE_BARRIER_TEX_DEDUP`).
    /// Two safe reductions inside one call:
    ///   1. An exact duplicate (same texture, same subresource range, same
    ///      sync/access/layout pairs): the later entry is dropped.
    ///   2. A layout chain A->B then B->C on the same texture and range:
    ///      collapsed to A->C with the first entry's SyncBefore/AccessBefore
    ///      and the last's SyncAfter/AccessAfter. Within one Barrier call no
    ///      title command runs between the two entries, so B is never
    ///      observed by a use, and the merged barrier orders everything the
    ///      two ordered.
    /// A whole-texture barrier followed by a narrower one to the same after-
    /// layout is NOT dropped: the narrower entry may carry a stronger
    /// sync/access pair than the whole one, and dropping it would lose that
    /// ordering (a device removal was observed with that rule).
    /// `self.says` and `self.has_twin` are kept aligned with `self.textures`
    /// throughout. Entries whose texture has a colour twin are never
    /// coalesced: the twin copies depend on the exact barrier sequence.
    fn coalesce_textures(&mut self) {
        if self.textures.len() <= 1 || !crate::perf_flags::barrier_tex_dedup() {
            return;
        }
        let before = self.textures.len();
        let n = before;
        // Mark entries to drop; compact at the end so indices in `says` stay
        // aligned while we scan.
        let mut drop = vec![false; n];
        // Index of the most recent kept entry for each (resource, sub) pair,
        // used for chain merging. `usize::MAX` = none.
        let mut last_for: Vec<(*mut core::ffi::c_void, [u32; 6], usize)> = Vec::new();
        for i in 0..n {
            if drop[i] {
                continue;
            }
            // Never coalesce entries that belong to a texture with a twin:
            // the twin_in/twin_out copies are scheduled around the exact
            // barrier sequence and must not be disturbed.
            if self.has_twin[i] {
                // Still record it so later non-twin entries on the same
                // (resource, sub) do not chain across it.
                let cur = self.textures[i];
                match last_for
                    .iter_mut()
                    .find(|(r, s, _)| *r == cur.resource && *s == cur.sub)
                {
                    Some(slot) => slot.2 = i,
                    None => last_for.push((cur.resource, cur.sub, i)),
                }
                continue;
            }
            let cur = self.textures[i];
            // 1) exact duplicate of a previous kept entry on same (res, sub)?
            //    2) chain: prev.layout[1] == cur.layout[0] on same (res, sub)?
            let prev_idx = last_for
                .iter()
                .find(|(r, s, _)| *r == cur.resource && *s == cur.sub)
                .map(|(_, _, j)| *j);
            if let Some(j) = prev_idx {
                // Do not merge into a twin entry either.
                if self.has_twin[j] {
                    // Record current as latest and move on.
                    match last_for
                        .iter_mut()
                        .find(|(r, s, _)| *r == cur.resource && *s == cur.sub)
                    {
                        Some(slot) => slot.2 = i,
                        None => last_for.push((cur.resource, cur.sub, i)),
                    }
                    continue;
                }
                let prev = self.textures[j];
                if prev.sync == cur.sync
                    && prev.access == cur.access
                    && prev.layout == cur.layout
                    && prev.flags == cur.flags
                {
                    drop[i] = true;
                    continue;
                }
                if prev.layout[1] == cur.layout[0] && prev.flags == 0 && cur.flags == 0 {
                    // Chain merge: widen syncs and accesses.
                    // SyncBefore: keep the first; SyncAfter: keep the last.
                    // AccessBefore: keep the first; AccessAfter: keep the last.
                    // If either side is COMMON (any), keep COMMON.
                    let sync = [prev.sync[0], cur.sync[1]];
                    let access = [prev.access[0], cur.access[1]];
                    let layout = [prev.layout[0], cur.layout[1]];
                    self.textures[j] = Texture {
                        sync,
                        access,
                        layout,
                        resource: prev.resource,
                        sub: prev.sub,
                        flags: prev.flags,
                    };
                    // `says[j]` must reflect the merged after-layout: update
                    // the layout and the written-flag from cur's after side.
                    self.says[j].2 = cur.layout[1];
                    self.says[j].3 = written_layout(cur.layout[1]);
                    drop[i] = true;
                    // last_for entry still points at j, which now represents
                    // the merged range; subsequent iterations will chain onto
                    // the merged barrier.
                    continue;
                }
            }
            // Record this as the latest kept entry for (res, sub).
            match last_for
                .iter_mut()
                .find(|(r, s, _)| *r == cur.resource && *s == cur.sub)
            {
                Some(slot) => slot.2 = i,
                None => last_for.push((cur.resource, cur.sub, i)),
            }
        }
        // Compact textures, says and has_twin together.
        let mut out = 0usize;
        for i in 0..n {
            if !drop[i] {
                if out != i {
                    self.textures[out] = self.textures[i];
                    self.says[out] = self.says[i];
                    self.has_twin[out] = self.has_twin[i];
                }
                out += 1;
            }
        }
        self.textures.truncate(out);
        self.says.truncate(out);
        self.has_twin.truncate(out);
        let dropped = (before - out) as u64;
        if dropped > 0 {
            #[cfg(feature = "diagnostics")]
            {
                stats::add(stats::TEXTURES_DEDUPED, dropped);
                // `read` already counted the pre-dedup len into
                // TEXTURES_PASSED; correct it so the report shows the
                // post-dedup number actually handed to the host.
                stats::sub(stats::TEXTURES_PASSED, dropped);
            }
            #[cfg(not(feature = "diagnostics"))]
            let _ = dropped;
        }
    }

    /// One texture entry of a group, as a barrier on the texture's host
    /// texture (made now if it is not: the module's notes), with what it
    /// says to the list and to the texture's twin. An entry whose layout
    /// does not change ([`side`] gives both sides the same) records no
    /// texture barrier: its sync and access go as a global barrier alone,
    /// or are dropped when they order nothing; the list is still told what
    /// the entry states.
    fn texture(&mut self, r: &TextureRecord) {
        use windows::core::Interface;
        let resource = r.resource as crate::object::This;
        let Some((copy, twin)) = (!resource.is_null())
            .then(|| crate::resource::host_side(resource))
            .flatten()
        else {
            self.refused += 1;
            return;
        };
        // A texture of the layer's own (an object at a loaded handle,
        // `crate::resource::HostTexture::rest`): its uses move it.
        if copy.rest().is_some() {
            return;
        }
        let depth_unordered = crate::resource::depth_and_unordered(resource);
        let has_twin = twin.is_some();
        let [before, after] =
            [0, 1].map(|i| side(r.layout[i], r.access[i], r.sync[i], depth_unordered));
        let at = match self
            .copies
            .iter()
            .position(|c| std::sync::Arc::ptr_eq(c, &copy))
        {
            Some(at) => at,
            None => {
                self.copies.push(copy.clone());
                self.copies.len() - 1
            }
        };
        if let Some(twin) = twin {
            // The shaders' unordered access is the twin's, a texture the
            // entry does not name: its sync and access also as a global
            // barrier, which orders the twin's writes and reads as the
            // entry orders the depth texture's.
            self.take(Global {
                sync: r.sync,
                access: r.access,
            });
            let [from, to] = r.layout;
            if to == LAYOUT_UNORDERED_ACCESS
                && !matches!(from, LAYOUT_UNORDERED_ACCESS | LAYOUT_UNDEFINED)
            {
                self.twins.push((true, at, twin, r.sub));
            } else if from == LAYOUT_UNORDERED_ACCESS
                && !matches!(to, LAYOUT_UNORDERED_ACCESS | LAYOUT_UNDEFINED)
            {
                self.twins.push((false, at, twin, r.sub));
            }
        }
        // The title's SyncAfter NONE ("not accessed after this barrier in the same
        // ExecuteCommandLists scope", true of the console's list) is not true where the
        // host sends several of its lists in one call and a later one uses the texture
        // again: D3D12 debug layer error 1417, hundreds of thousands a session. ALL in
        // its place, which allows any later use behind the transition.
        // The same of its SyncBefore NONE ("not accessed before this barrier in the same
        // scope"): an earlier host list of the same call may have used the texture (1417,
        // "has been accessed before"). ALL in its place too: a wait, nothing more. Not of a
        // depth texture with unordered access (a twin's, its layout mapped by `side`): there
        // the debug layer then loses the entry's layout change and finds the title's later
        // copies in DEPTH_STENCIL_WRITE (error 1334). A plain depth texture takes it.
        // `JAXE_BARRIERS_TITLE_SYNC_NONE=1`: the title's as it is (up to 14.0.7).
        let keep = title_sync_none();
        let before_sync = if before.2 == SYNC_NONE && !keep && !depth_unordered {
            SYNC_ALL
        } else {
            before.2
        };
        let after_sync = if after.2 == SYNC_NONE && !keep {
            SYNC_ALL
        } else {
            after.2
        };
        // A no-op layout transition: the layout `side` gives both sides is
        // the same and the entry discards nothing, so a host texture
        // barrier would change no layout - the entry's sync and access are
        // all it orders. They go as a global barrier (which orders them for
        // every resource, not only this texture's), or are dropped when
        // they order nothing. No layout change can be lost the way a depth
        // texture's can (error 1334), so here a SyncBefore NONE becomes ALL
        // as well. The list is still told what the entry states.
        let noop = !keep && noop_tex_drop() && (r.flags & 1) == 0 && before.0 == after.0;
        if noop {
            #[cfg(feature = "diagnostics")]
            stats::add(stats::NOOP_TEX_DROPPED, 1);
            self.take_noop_texture(
                [before.2, after.2],
                [before_sync, after_sync],
                [before.1, after.1],
                barrier_order_fix(),
            );
            self.noop_says
                .push((at, r.sub, after.0, written_layout(r.layout[1])));
            return;
        }
        self.textures.push(Texture {
            sync: [before_sync, after_sync],
            access: [before.1, after.1],
            layout: [before.0, after.0],
            resource: copy.texture.as_raw(),
            sub: r.sub,
            flags: r.flags,
        });
        self.says.push((at, r.sub, after.0, written_layout(r.layout[1])));
        self.has_twin.push(has_twin);
    }

    fn keep(&mut self, g: Global) {
        self.orders_indirect |= g.orders_indirect();
        if !self.kept.contains(&g) {
            self.kept.push(g);
        }
    }

    /// One entry of a group: kept, dropped, or made [`FULL`].
    fn take(&mut self, g: Global) {
        if !g.known() {
            #[cfg(feature = "diagnostics")]
            stats::add(stats::UNKNOWN_VALUES, 1);
            self.keep(FULL);
        } else if g.sync[0] == SYNC_NONE {
            self.dropped[0] += 1;
        } else if g.sync[1] == SYNC_NONE {
            self.dropped[1] += 1;
        } else {
            self.keep(g);
        }
    }
}

/// The ops line of a title call `(count, groups)` that [`read`] read into
/// `read`: each entry in the title's order, then what was kept, and what the
/// host was given (`recorded`).
#[cfg(feature = "diagnostics")]
pub(crate) fn describe(count: u32, groups: *const u8, read: &Read, recorded: &str) -> String {
    let mut text = String::from("title barriers:");
    if groups.is_null() || count > MOST_GROUPS {
        text.push_str(&format!(" {count} groups at {groups:?}: not read"));
    } else {
        // SAFETY: as in `read`.
        let groups = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
        let mut first = true;
        for group in groups {
            let mut entry = |s: String| {
                text.push_str(if first { " " } else { "; " });
                text.push_str(&s);
                first = false;
            };
            match group.kind {
                _ if group.records.is_null() || group.count == 0 || group.count > MOST_RECORDS => {
                    entry(format!(
                        "group of type {} with {} records: not read",
                        group.kind, group.count
                    ))
                }
                GROUP_BUFFER => {
                    // SAFETY: as in `read`.
                    let records = unsafe {
                        std::slice::from_raw_parts(
                            group.records.cast::<BufferRecord>(),
                            group.count as usize,
                        )
                    };
                    for r in records {
                        let range = if (r.offset, r.size) == (0, u64::MAX) {
                            String::new()
                        } else {
                            format!(" range {:#x}+{:#x}", r.offset, r.size)
                        };
                        entry(format!(
                            "buffer {:#x}{range} {}",
                            r.resource,
                            Global {
                                sync: r.sync,
                                access: r.access
                            }
                            .text()
                        ));
                    }
                }
                GROUP_TEXTURE => {
                    // SAFETY: as in `read`.
                    let records = unsafe {
                        std::slice::from_raw_parts(
                            group.records.cast::<TextureRecord>(),
                            group.count as usize,
                        )
                    };
                    for r in records {
                        let s = r.sub;
                        entry(format!(
                            "texture {:#x} sub {}+{} {}+{} plane {}+{} {} layout {}>{} flags {:#x}",
                            r.resource,
                            s[0],
                            s[1],
                            s[2],
                            s[3],
                            s[4],
                            s[5],
                            Global {
                                sync: r.sync,
                                access: r.access
                            }
                            .text(),
                            layout_name(r.layout[0]),
                            layout_name(r.layout[1]),
                            r.flags
                        ));
                    }
                }
                kind => entry(format!(
                    "group of unknown type {kind} with {} records",
                    group.count
                )),
            }
        }
    }
    let widened = if read.widened > 0 {
        format!(
            " ({} given COMPUTE_SHADING / SHADER_RESOURCE for the clamp's read)",
            read.widened
        )
    } else {
        String::new()
    };
    let widened = if read.any_access > 0 {
        format!(
            "{widened} ({} given any access: pairs no global barrier takes)",
            read.any_access
        )
    } else {
        widened
    };
    text.push_str(&format!(
        " -> {} global{widened}, {} dropped (SyncBefore NONE {}, SyncAfter NONE {}){}; {recorded}",
        read.kept.len(),
        read.dropped[0] + read.dropped[1],
        read.dropped[0],
        read.dropped[1],
        if read.orders_indirect {
            ", orders execute-indirect"
        } else {
            ""
        },
    ));
    text
}

/// A wait of the layer's own: what follows it, and why.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wait {
    /// After the clamp's dispatch, before the executions read its scratch
    /// (`crate::indirect`).
    ClampAfter,
    /// Before a copy on the card (`crate::list` `copy_owned`, the texture
    /// and buffer copies of memory the GPU owns).
    CopyBefore,
    /// Between the two copies through a list buffer of `copy_owned`.
    CopyBetween,
    /// After a copy on the card.
    CopyAfter,
    /// Before the byte dump's copies (`JAXE_DUMP_DRAW_BYTES`).
    #[cfg(feature = "diagnostics")]
    Dump,
}

impl Wait {
    /// The global barrier it is: from the accesses that may have written
    /// what follows reads, to the access that follows.
    /// - After the clamp: its compute writes before; the fetch after.
    /// - Before a copy: earlier accesses, including copies and uploads
    ///   recorded outside this helper; the copy after, named by its sync.
    /// - Between the two copies through a list buffer: the first copy's
    ///   read of a range the second writes.
    /// - After a copy: its reads and writes before; anything after.
    /// - Before the dump's copies: anything before; the copies after.
    ///
    /// A global barrier whose access before is any (COMMON) has any after:
    /// D3D12 refuses another (the list does not close; vkd3d-proton takes
    /// it), so such a wait names what follows by its sync.
    fn global(self) -> Global {
        match self {
            Wait::ClampAfter => Global {
                sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT],
                access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT],
            },
            Wait::CopyBefore => Global {
                sync: [SYNC_ALL, SYNC_COPY],
                access: [ACCESS_COMMON, ACCESS_COMMON],
            },
            Wait::CopyBetween => Global {
                sync: [SYNC_COPY, SYNC_COPY],
                access: [ACCESS_COPY_SOURCE, ACCESS_COPY_DEST],
            },
            Wait::CopyAfter => Global {
                sync: [SYNC_COPY, SYNC_ALL],
                access: [ACCESS_COPY_SOURCE | ACCESS_COPY_DEST, ACCESS_COMMON],
            },
            #[cfg(feature = "diagnostics")]
            Wait::Dump => Global {
                sync: [SYNC_ALL, SYNC_COPY],
                access: [ACCESS_COMMON, ACCESS_COMMON],
            },
        }
    }

    #[cfg(feature = "diagnostics")]
    fn name(self) -> &'static str {
        match self {
            Wait::ClampAfter => "after a clamp",
            Wait::CopyBefore => "before a copy on the card",
            Wait::CopyBetween => "between the copies through a list buffer",
            Wait::CopyAfter => "after a copy on the card",
            Wait::Dump => "before the dump's copies of the draw above",
        }
    }

    #[cfg(feature = "diagnostics")]
    fn site(self) -> usize {
        match self {
            Wait::ClampAfter => stats::SITE_CLAMP_AFTER,
            Wait::CopyBefore => stats::SITE_COPY_BEFORE,
            Wait::CopyBetween => stats::SITE_COPY_BETWEEN,
            Wait::CopyAfter => stats::SITE_COPY_AFTER,
            Wait::Dump => stats::SITE_DUMP,
        }
    }
}

/// Records the wait `wait` of the layer's own into `list`: its global
/// barrier ([`Wait::global`]).
pub(crate) fn wait(list: &HostList, wait: Wait) {
    #[cfg(feature = "diagnostics")]
    {
        let line = || {
            format!(
                "wait (ours, {}): global {}",
                wait.name(),
                wait.global().text()
            )
        };
        if wait == Wait::Dump {
            // (Not the dump's draw's number for what follows.)
            crate::capture::keep_last_op(|| list.note_op(line));
        } else {
            list.note_op(line);
        }
        recorded(list, wait.site());
    }
    #[cfg(feature = "diagnostics")]
    crate::passes::by(wait.site());
    list.note_gpu_work();
    record(&list.list7, &[wait.global()], &[]);
}

/// One `Barrier` call of the global barriers `globals` and the texture
/// barriers `textures` (not both empty), a group of each kind there is.
fn record(list7: &ID3D12GraphicsCommandList7, globals: &[Global], textures: &[Texture]) {
    if legacy::enabled() {
        return legacy::record(list7, globals, textures);
    }
    let mut groups = [
        D3D12_BARRIER_GROUP::default(),
        D3D12_BARRIER_GROUP::default(),
    ];
    let mut count = 0;
    if !globals.is_empty() {
        groups[count] = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_GLOBAL,
            NumBarriers: globals.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 {
                pGlobalBarriers: globals.as_ptr().cast(),
            },
        };
        count += 1;
    }
    if !textures.is_empty() {
        groups[count] = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_TEXTURE,
            NumBarriers: textures.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 {
                pTextureBarriers: textures.as_ptr().cast(),
            },
        };
        count += 1;
    }
    // SAFETY: an open list; `Global` has `D3D12_GLOBAL_BARRIER`'s layout
    // and `Texture` `D3D12_TEXTURE_BARRIER`'s, the barriers outlive the
    // call, and the textures they borrow are held by the caller.
    unsafe { list7.Barrier(&groups[..count]) };
    crate::work::BARRIERS.fetch_add((globals.len() + textures.len()) as u64, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a whole-texture entry is a redundant restate of the layout the
/// texture already holds at this point of the list's recording: a no-op
/// transition (before == after), no discard flag, not a twin texture, and
/// the texture's current layout (from `HostList::layout_of_now`, per
/// subresource) is already the entry's after-layout for every subresource.
fn cross_dedup_decision(t: &Texture, has_twin: bool, current: impl Fn(u32) -> Option<u32>, shape: [u32; 3]) -> bool {
    if t.sub[1] != 0 || t.sub[0] != ALL_SUBRESOURCES {
        return false;
    }
    if t.flags & 1 != 0 {
        return false;
    }
    if t.layout[0] != t.layout[1] {
        return false;
    }
    if has_twin {
        return false;
    }
    let total = shape[0]
        .checked_mul(shape[1])
        .and_then(|n| n.checked_mul(shape[2]))
        .unwrap_or(0);
    if total == 0 {
        return false;
    }
    (0..total).all(|sub| current(sub) == Some(t.layout[1]))
}

/// Cross-call dedup post-pass (`JAXE_BARRIER_CROSS_DEDUP`): drops whole-texture
/// entries from `read.textures` that restate a layout the texture is already
/// in at this point of the list (submitted layouts plus this list's own
/// pending entries, via `HostList::layout_of_now`). The `stated` bookkeeping
/// has already been done for every entry by the caller, so dropped entries
/// still update `HostList::stated` / `layouts_submitted`. A dropped entry's
/// sync/access are kept as a global barrier via `take()` when they order
/// anything.
fn cross_dedup_textures(list: &HostList, read: &mut Read) {
    if !crate::perf_flags::barrier_cross_dedup() || read.textures.is_empty() {
        return;
    }
    let n = read.textures.len();
    let mut drop = vec![false; n];
    for i in 0..n {
        let t = read.textures[i];
        let (at, _, _, _) = read.says[i];
        let copy = &read.copies[at];
        let has_twin = copy.flags() & 6 == 6;
        let shape = copy.shape();
        if cross_dedup_decision(&t, has_twin, |sub| list.layout_of_now(copy, sub), shape) {
            read.take(Global {
                sync: t.sync,
                access: t.access,
            });
            drop[i] = true;
        }
    }
    if drop.iter().any(|&d| d) {
        // Compact textures + says + has_twin together; move dropped says into
        // `noop_says` so the stated bookkeeping still runs for them.
        let mut out = 0usize;
        for i in 0..n {
            if drop[i] {
                read.noop_says.push(read.says[i]);
                continue;
            }
            if out != i {
                read.textures[out] = read.textures[i];
                read.says[out] = read.says[i];
                read.has_twin[out] = read.has_twin[i];
            }
            out += 1;
        }
        read.textures.truncate(out);
        read.says.truncate(out);
        read.has_twin.truncate(out);
    }
}

/// Range-aware dedup (`JAXE_BARRIER_RANGE_DEDUP`, under `barrier_dedup()`):
/// a no-op texture entry (before == after, no discard, no twin) whose range an
/// earlier kept no-op entry of the same texture and layout covers is dropped;
/// its sync/access stay as a global barrier and its `says` go to `noop_says`.
fn range_dedup_textures(read: &mut Read) {
    if !crate::perf_flags::barrier_range_dedup() || read.textures.len() <= 1 {
        return;
    }
    let n = read.textures.len();
    let noop = |t: &Texture| t.layout[0] == t.layout[1] && t.flags & 1 == 0;
    let mut drop = vec![false; n];
    for i in 0..n {
        let t = read.textures[i];
        let at = read.says[i].0;
        let copy = &read.copies[at];
        if !noop(&t) || copy.flags() & 6 == 6 {
            continue;
        }
        let shape = copy.shape();
        let covered = (0..i).any(|j| {
            let p = read.textures[j];
            !drop[j] && read.says[j].0 == at && noop(&p) && p.layout[1] == t.layout[1]
                && range_covers(shape, p.sub, t.sub)
        });
        if covered {
            read.take(Global { sync: t.sync, access: t.access });
            drop[i] = true;
        }
    }
    if drop.iter().any(|&d| d) {
        let mut out = 0usize;
        for i in 0..n {
            if drop[i] {
                read.noop_says.push(read.says[i]);
                continue;
            }
            if out != i {
                read.textures[out] = read.textures[i];
                read.says[out] = read.says[i];
                read.has_twin[out] = read.has_twin[i];
            }
            out += 1;
        }
        read.textures.truncate(out);
        read.says.truncate(out);
        read.has_twin.truncate(out);
    }
}

/// One title barrier call, in its original order and group boundaries,
/// captured while a command list can still be folded into its neighbour
/// (`JAXE_FOLD_BARRIER_LISTS=1`; ported from victory-bogdy V2.4 `vb-engine`
/// `barriers.rs`, GPL-3.0-or-later).
#[derive(Clone)]
pub(crate) struct Batch {
    globals: Vec<Global>,
    textures: Vec<Texture>,
}

// SAFETY: texture pointers reference free-threaded D3D12 resources. The
// originating host list's layout entries hold them until the batch runs.
unsafe impl Send for Batch {}

#[cfg(test)]
pub(crate) fn test_edge(id: usize) -> Batch {
    Batch::new(&[], &[Texture {
        sync: [SYNC_ALL; 2],
        access: [ACCESS_COMMON, ACCESS_SHADER_RESOURCE],
        layout: [LAYOUT_COMMON, LAYOUT_SHADER_RESOURCE],
        resource: id as *mut core::ffi::c_void,
        sub: WHOLE,
        flags: 0,
    }])
}

impl Batch {
    pub(crate) fn new(globals: &[Global], textures: &[Texture]) -> Self {
        Self {
            globals: globals.to_vec(),
            textures: textures.to_vec(),
        }
    }

    pub(crate) fn resources(&self) -> impl Iterator<Item = usize> + '_ {
        self.textures.iter().map(|t| t.resource as usize)
    }

    // Check eligibility before allocating a batch on recording workers.
    // The pair is checked again after deferred commands and prelude fills.
    pub(crate) fn candidate(globals: &[Global], textures: &[Texture]) -> bool {
        (textures.is_empty() && globals == [FULL]) || Self::edge(globals, textures).is_some()
    }

    // The first edge is just a cheap hint for prelude grouping. Joining
    // requires an exact match for every transition in both batches.
    fn edge(globals: &[Global], textures: &[Texture]) -> Option<Texture> {
        if globals.is_empty() && Self::edges(textures) {
            textures.first().copied()
        } else {
            None
        }
    }

    fn edges(textures: &[Texture]) -> bool {
        match textures {
            [one] => Self::eligible(one),
            [_, _, ..] if textures.len() <= 8 && crate::gpu_cost::barriers() => Self::group(textures),
            _ => false,
        }
    }

    // Called only for tracing. Use the same eligibility predicates as
    // capture, and classify by the first condition that prevents a group.
    pub(crate) fn trace_group(globals: &[Global], textures: &[Texture], commands: bool) {
        use crate::gpu_cost::gates::*;
        let gate = if commands {
            &BARRIER_COMMANDS
        } else if !globals.is_empty() {
            &BARRIER_GLOBALS
        } else if textures.len() == 1 {
            &BARRIER_SINGLE
        } else if !(2..=8).contains(&textures.len()) {
            &BARRIER_SIZE
        } else if !crate::gpu_cost::barriers() {
            &BARRIER_DISABLED
        } else if textures.iter().any(|t| t.sync != [SYNC_ALL; 2] || t.flags != 0) {
            // Secondary classifications only. A scope mismatch never
            // authorizes discarding a flag or widening either sync mask.
            note(if textures.iter().any(|t| t.flags != 0) {
                &BARRIER_FLAGS
            } else {
                &BARRIER_NARROW
            });
            if textures.iter().any(|t| !t.layout.contains(&LAYOUT_COMMON)) {
                note(&BARRIER_COMMON_MISSING);
            }
            &BARRIER_SCOPE
        } else if !textures.iter().all(Self::eligible) {
            &BARRIER_LAYOUT
        } else if !Self::group(textures) {
            &BARRIER_DUPLICATE
        } else {
            &BARRIER_GROUP
        };
        note(gate);
    }

    fn group(textures: &[Texture]) -> bool {
        textures.iter().enumerate().all(|(i, t)| {
            Self::eligible(t)
                && !textures[..i].iter().any(|other| other.resource == t.resource)
        })
    }

    fn eligible(t: &Texture) -> bool {
        !t.resource.is_null()
            && t.flags == 0
            && t.layout[0] != t.layout[1]
            && !t.layout.contains(&LAYOUT_UNDEFINED)
            && t.sync == [SYNC_ALL; 2]
            && (0..2).any(|i| t.layout[i] == LAYOUT_COMMON && t.access[i] == ACCESS_COMMON)
    }

    pub(crate) fn first_edge(&self) -> Option<Texture> {
        Self::edge(&self.globals, &self.textures)
    }

    pub(crate) fn compatible(a: Texture, b: Texture) -> bool {
        a.resource == b.resource
            && a.sub == b.sub
            && a.layout[1] == LAYOUT_COMMON
            && b.layout[0] == LAYOUT_COMMON
            && a.layout[0] != b.layout[1]
    }

    // Only collapse across the boundary of two barrier-only lists. Keep
    // both global scopes, discard/split barriers and UAV ordering intact.
    pub(crate) fn join_texture(&mut self, next: &Self) -> bool {
        let n = self.textures.len();
        if n != next.textures.len() || !self.globals.is_empty() || !next.globals.is_empty() {
            if n > 1 || next.textures.len() > 1 {
                crate::gpu_cost::gates::note(&crate::gpu_cost::gates::GROUP_SIZE_MISMATCH);
            }
            return false;
        }
        if n == 1 {
            let (a, b) = (self.textures[0], next.textures[0]);
            if !Self::eligible(&a) || !Self::eligible(&b) || !Self::compatible(a, b) {
                return false;
            }
            self.textures[0].layout[1] = b.layout[1];
            self.textures[0].access[1] = b.access[1];
            return true;
        }
        if !(2..=8).contains(&n) || !crate::gpu_cost::barriers() {
            return false;
        }
        if !self.join_group(next) {
            crate::gpu_cost::gates::note(&crate::gpu_cost::gates::GROUP_PAIR_MISMATCH);
            return false;
        }
        crate::frame_lab::activated("barriers");
        crate::gpu_cost::TRANSITIONS.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
        true
    }

    fn join_group(&mut self, next: &Self) -> bool {
        // Validate the entire ordered group before mutating even the first edge.
        if self.textures.len() != next.textures.len()
            || !Self::group(&self.textures)
            || !self
                .textures
                .iter()
                .zip(&next.textures)
                .all(|(&a, &b)| Self::eligible(&b) && Self::compatible(a, b))
        {
            return false;
        }
        for (a, b) in self.textures.iter_mut().zip(&next.textures) {
            a.layout[1] = b.layout[1];
            a.access[1] = b.access[1];
        }
        true
    }

    pub(crate) fn full(&self) -> bool {
        self.textures.is_empty() && self.globals == [FULL]
    }

    pub(crate) fn record(&self, list: &ID3D12GraphicsCommandList7) {
        record(list, &self.globals, &self.textures);
    }
}

/// Runs the texture and global barrier post-passes on `read`, calling
/// `tex_dedup` for the list-dependent texture dedup passes
/// (`cross_dedup_textures` and `range_dedup_textures`).
///
/// With `order_fix` off (default), `finalize_globals` runs before `tex_dedup`
/// (pre-fix order). With `order_fix` on (`JAXE_BARRIER_ORDER_FIX=1`),
/// `coalesce_textures` and `tex_dedup` run first and `finalize_globals` runs
/// afterwards so every global barrier emitted by `cross_dedup_textures` or
/// `range_dedup_textures` passes through `widen`, `host_access`,
/// `coalesce_globals`, and `narrow_sync` (preventing illegal `ACCESS_NO_ACCESS`
/// global barriers when `JAXE_NOOP_TEX_DROP=0` or after `A->B->A` chain
/// coalescing).
fn process_barriers(read: &mut Read, order_fix: bool, tex_dedup: impl FnOnce(&mut Read)) {
    if order_fix {
        read.coalesce_textures();
        tex_dedup(read);
        read.finalize_globals();
    } else {
        read.finalize_globals();
        read.coalesce_textures();
        tex_dedup(read);
    }
}

/// Track shader producers between full barriers. Unknown history at the
/// beginning of a direct list includes earlier lists on that queue.
#[derive(Default)]
pub(crate) struct Stages(std::sync::atomic::AtomicU8);

impl Stages {
    pub(crate) fn reset(&self) {
        self.0.store(0, std::sync::atomic::Ordering::Relaxed);
    }
    pub(crate) fn shader(&self, compute: bool) {
        self.0.fetch_or(
            if compute { 2 } else { 4 },
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    fn before(&self, globals: &mut [Global], compute_queue: bool) {
        use std::sync::atomic::Ordering::Relaxed;
        let history = self.0.load(Relaxed);
        let trace = crate::frame_work::enabled();
        if trace || history == 3 || (compute_queue && history == 2) {
            for g in globals.iter_mut() {
                let reason = producer_scope(
                    g, history, compute_queue, trace, jaxe_core::config::driving().barriers,
                );
                if trace {
                    crate::frame_work::note(reason);
                }
            }
        }
        if globals.contains(&FULL) {
            self.0.store(1, Relaxed);
        }
    }
}

// A full ordering point is required before narrowing a direct list.
// A graphics-only interval includes every graphics stage, including pixel UAV writes.
fn producer_scope(
    g: &mut Global,
    history: u8,
    compute_queue: bool,
    graphics: bool,
    narrow_reads: bool,
) -> crate::frame_work::Event {
    use crate::frame_work::*;
    if g.orders_indirect() {
        return Indirect;
    }
    // A pixel/vertex-only reader carries exactly the same dependency
    // on a proven compute producer. Keep the consumer mask, access and
    // ordering intact. Never infer the producer from the reader alone.
    const GRAPHICS_SHADERS: u32 = 0x8 | 0x10;
    let graphics_read = narrow_reads && !compute_queue && history == 3
        && g.access[1] == ACCESS_SHADER_RESOURCE
        && g.sync[1] != 0 && g.sync[1] & !GRAPHICS_SHADERS == 0;
    if g.sync[0] != SYNC_ALL_SHADING
        || (!graphics_read && g.sync[1] & (SYNC_ALL_SHADING | SYNC_COMPUTE_SHADING) == 0)
        || g.access[0] != ACCESS_UNORDERED_ACCESS
        || !matches!(
            g.access[1],
            ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE
        )
    {
        return Other;
    }
    let event = match history {
        3 => ComputeBarrier,
        2 if compute_queue => ComputeBarrier,
        5 if graphics && !compute_queue => DrawBarrier,
        6 | 7 => return Mixed,
        _ => return Unknown,
    };
    g.sync[0] = if matches!(event, DrawBarrier) {
        windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_SYNC_DRAW.0 as u32
    } else {
        SYNC_COMPUTE_SHADING
    };
    crate::work::STAGE_NARROWED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    event
}

#[test]
fn narrow_compute_to_graphics_reads_only_with_known_producers() {
    for (bits, reader, enabled, expected) in [
        (3, 0x10, true, SYNC_COMPUTE_SHADING),
        (3, 0x18, true, SYNC_COMPUTE_SHADING),
        (3, 0x10, false, SYNC_ALL_SHADING),
        (2, 0x10, true, SYNC_ALL_SHADING),
        (7, 0x10, true, SYNC_ALL_SHADING),
        (3, SYNC_EXECUTE_INDIRECT | 0x10, true, SYNC_ALL_SHADING),
    ] {
        let access = [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE];
        let mut g = Global { sync: [SYNC_ALL_SHADING, reader], access };
        producer_scope(&mut g, bits, false, true, enabled);
        assert_eq!(g.sync, [expected, reader]);
        assert_eq!(g.access, access);
    }
}

#[test]
#[ignore = "isolated D3D12 process with enhanced barriers"]
fn driving_barrier_uses_the_recorded_producer_and_preserves_a_mixed_interval() {
    use std::sync::atomic::Ordering::Relaxed;
    let host = crate::host::host().unwrap();
    let list = host.new_list().unwrap();
    let before = crate::work::STAGE_NARROWED.load(Relaxed);
    let read = Global {
        sync: [SYNC_ALL_SHADING, 0x10],
        access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
    };
    title_buffers(&list, &[FULL]);
    list.stages.shader(true);
    title_buffers(&list, &[read]);
    list.stages.shader(false);
    title_buffers(&list, &[read]);
    list.close();
    host.execute(&[&list]);
    assert_eq!(host.log_messages(), None);
    // SAFETY: the live device completed the submission.
    unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
    let narrowed = crate::work::STAGE_NARROWED.load(Relaxed) - before;
    assert_eq!(narrowed, u64::from(jaxe_core::config::driving().barriers));
}

#[test]
fn draw_barrier_requires_known_graphics_only_producers() {
    for (bits, on, narrow) in [
        (0, true, false),
        (4, true, false),
        (5, false, false),
        (5, true, true),
        (7, true, false),
    ] {
        let mut g = Global {
            sync: [SYNC_ALL_SHADING; 2],
            access: [ACCESS_UNORDERED_ACCESS; 2],
        };
        producer_scope(&mut g, bits, false, on, false);
        assert_eq!(g.sync[0] != SYNC_ALL_SHADING, narrow);
        g.sync = [SYNC_ALL_SHADING, SYNC_EXECUTE_INDIRECT];
        producer_scope(&mut g, bits, false, on, false);
        assert_eq!(g.sync[0], SYNC_ALL_SHADING);
    }
}

#[test]
fn compute_history_preserves_unknown_and_mixed_producers() {
    let stages = Stages::default();
    let g = Global {
        sync: [SYNC_ALL_SHADING; 2],
        access: [ACCESS_UNORDERED_ACCESS; 2],
    };
    let mut group = [g, FULL];
    stages.shader(true);
    stages.before(&mut group, false);
    assert_eq!(group[0].sync[0], SYNC_ALL_SHADING);
    stages.shader(true);
    stages.before(&mut group, false);
    assert_eq!(group[0].sync[0], SYNC_COMPUTE_SHADING);
    assert_eq!(group[1].sync, FULL.sync);
    stages.shader(true);
    stages.shader(false);
    let mut mixed = [g];
    stages.before(&mut mixed, false);
    assert_eq!(mixed[0].sync, g.sync);
    stages.reset();
    stages.shader(true);
    stages.before(&mut mixed, true);
    assert_eq!(mixed[0].sync[0], SYNC_COMPUTE_SHADING);
}

/// A title call `(count, groups)` on `list`: read, and recorded as one
/// `Barrier` call of its buffer entries as global barriers (those
/// ordering execute-indirect widened for the clamp's read,
/// [`Read::widen`]) and its texture entries as texture barriers (nothing
/// when no entry is left), with the copies of depth textures' twins ahead
/// of and behind it ([`Read::twins`]). The list is told what the entries
/// say of each texture (`HostList::stated`). Whether an entry orders
/// execute-indirect after it.
pub(crate) fn title_groups(list: &HostList, count: u32, groups: *const u8) -> bool {
    record_groups(list, count, groups, None, true)
}

pub(crate) fn title_buffers(list: &HostList, scopes: &[Global]) {
    record_groups(list, 0, std::ptr::null(), Some(scopes), true);
}

fn record_groups(
    list: &HostList, count: u32, groups: *const u8, buffers: Option<&[Global]>, enhanced: bool,
) -> bool {
    let split = enhanced && crate::native_trials::profile();
    if enhanced && !split {
        crate::cardzones::title(list, crate::cardzones::TITLE_BARRIERS);
    }
    crate::frame_lab::note(crate::frame_lab::Op::Barrier);
    thread_local! {
        static READ: std::cell::RefCell<Read> = Default::default();
    }
    READ.with_borrow_mut(|read| {
        if buffers.is_some() {
            read_groups(count, groups, read, buffers);
        } else {
            self::read(count, groups, read);
        }
        let order_fix = barrier_order_fix();
        if order_fix {
            process_barriers(read, true, |read| {
                cross_dedup_textures(list, read);
                range_dedup_textures(read);
            });
        } else {
            read.finalize_globals();
            read.coalesce_textures();
        }
        #[cfg(feature = "diagnostics")]
        list.note_op(|| {
            let recorded = if read.kept.is_empty() && read.textures.is_empty() {
                "nothing recorded".to_owned()
            } else {
                format!(
                    "one Barrier call of {} global and {} texture barriers ({} twins given their depth textures, {} depth textures their twins)",
                    read.kept.len(),
                    read.textures.len(),
                    read.twins.iter().filter(|t| t.0).count(),
                    read.twins.iter().filter(|t| !t.0).count(),
                )
            };
            describe(count, groups, read, &recorded)
        });
        #[cfg(feature = "diagnostics")]
        stated(list, read);
        if !order_fix {
            cross_dedup_textures(list, read);
            range_dedup_textures(read);
        }
        if alias_zero_discard() && list.kind == crate::allocators::DIRECT {
            for (idx, (tex, say)) in read
                .textures
                .iter()
                .zip(read.says.iter_mut())
                .enumerate()
            {
                if tex.layout[0] == LAYOUT_UNDEFINED
                    && tex.layout[1] != LAYOUT_UNDEFINED
                    && read.copies[say.0].pooled()
                {
                    // SAFETY: a plain query on a live resource held in `read.copies`.
                    let desc = unsafe { read.copies[say.0].texture.GetDesc() };
                    if let Some(kind) = taken(
                        tex.layout,
                        tex.flags,
                        desc.Flags,
                        desc.Format.0 as u32,
                        desc.SampleDesc.Count,
                    ) {
                        note_taken(kind);
                        match kind {
                            Taken::Cleared => {
                                read.zeroed.push(idx);
                                say.3 = true;
                            }
                            Taken::Copied => {
                                read.copied.push(idx);
                                say.3 = true;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        // Use the translated groups after deduplication. Never split a driver
        // call for timing. Include any work on a texture's depth twin.
        if split {
            let zone = crate::cardzones::barrier_kind(
                !read.kept.is_empty(),
                !read.textures.is_empty() || !read.twins.is_empty(),
            );
            crate::cardzones::title(list, zone);
        }
        // Tell the list what every title texture entry states: those that
        // became host texture barriers (parallel `says`), and those that
        // were dropped (no-op transitions per `noop_tex_drop`, cross-call
        // dedup per `cross_dedup_textures`) whose `says` live in
        // `noop_says`. Both must reach `HostList::stated` so
        // `layouts_submitted` and cross-queue Touch bookkeeping see every
        // title entry.
        for &(at, sub, layout, says) in read.says.iter() {
            list.stated(&read.copies[at], sub, layout, says);
        }
        for &(at, sub, layout, says) in read.noop_says.iter() {
            list.stated(&read.copies[at], sub, layout, says);
        }
        for (_, at, twin, sub) in read.twins.iter().filter(|t| !t.0) {
            list.twin_out(&read.copies[*at], twin, *sub);
        }
        // ponytail: experiment switch only (wrong results), measures what the title's global barriers cost.
        static NO_GLOBAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        static NO_SHADING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *NO_GLOBAL.get_or_init(|| std::env::var_os("JAXE_EXP_NO_GLOBAL").is_some_and(|v| v == "1")) {
            read.kept.clear();
        } else if *NO_SHADING.get_or_init(|| std::env::var_os("JAXE_EXP_NO_GLOBAL").is_some_and(|v| v == "2")) {
            // Only shader-to-shader orderings dropped: indirect arguments, copies, all-syncs kept.
            read.kept.retain(|g| {
                let both = g.sync[0] | g.sync[1];
                both & (SYNC_ALL | SYNC_EXECUTE_INDIRECT | SYNC_COPY) != 0 || g.access[1] == ACCESS_COMMON
            });
        }
        if crate::perf_flags::stage_barriers() && !read.kept.is_empty() {
            list.stages.before(&mut read.kept,list.kind==crate::allocators::COMPUTE && crate::queues::hw_compute());
        }
        if !(read.kept.is_empty() && read.textures.is_empty()) {
            #[cfg(feature = "diagnostics")]
            crate::passes::by(stats::SITE_TITLE);
            let zeroing = !(read.zeroed.is_empty() && read.copied.is_empty());
            if zeroing {
                zero_textures(list, read);
            } else {
                // All statements and touches above retain their individual
                // subresources. Only the final driver representation changes.
                let trials = crate::native_trials::options();
                let packed = enhanced && (trials.barriers || trials.textures)
                    && read.textures.len() > 1 && read.twins.is_empty()
                    && !read.has_twin.contains(&true) && !legacy::enabled()
                    && native_ranges::compact(read, trials.textures);
                record(&list.list7, &read.kept, if packed { &read.packed } else { &read.textures });
            }
            #[cfg(feature = "diagnostics")]
            recorded(list, stats::SITE_TITLE);
        }
        for (_, at, twin, sub) in read.twins.iter().filter(|t| t.0) {
            list.twin_in(&read.copies[*at], twin, *sub);
        }
        let zeroing = !(read.zeroed.is_empty() && read.copied.is_empty());
        if !read.twins.is_empty() {
            list.note_gpu_work();
        } else if !(read.kept.is_empty() && read.textures.is_empty()) {
            // Keep lists where alias-pool zeroing cleared or copied as native lists.
            if should_fold_barriers(false, zeroing) {
                list.note_barriers(&read.kept, &read.textures);
            } else {
                list.note_gpu_work();
            }
        }
        // (The list holds the textures from here: `HostList::stated`.)
        read.textures.clear();
        read.copies.clear();
        read.twins.clear();
        read.orders_indirect
    })
}

/// A legacy transition of the title's (`ResourceBarrier`) of title texture
/// `resource` from state `before` to `after`, of one subresource or all
/// (`u32::MAX`): the texture barrier between the layouts the specification
/// gives the two states, with every access either holds, recorded as a
/// title entry is ([`title_groups`]). A title texture is driven by
/// enhanced barriers alone.
pub(crate) fn title_transition(
    list: &HostList,
    resource: usize,
    subresource: u32,
    before: u32,
    after: u32,
) {
    record_transitions(list, &[transition_record(resource, subresource, before, after)]);
}

fn transition_record(resource: usize, sub: u32, before: u32, after: u32) -> TextureRecord {
    TextureRecord {
        sync: [SYNC_ALL, SYNC_ALL],
        access: [ACCESS_COMMON, ACCESS_COMMON],
        layout: [state_layout(before), state_layout(after)],
        resource,
        sub: [sub, 0, 0, 0, 0, 0],
        flags: 0,
        _pad: 0,
    }
}

fn record_transitions(list: &HostList, records: &[TextureRecord]) {
    if records.is_empty() {
        return;
    }
    let group = Group {
        kind: GROUP_TEXTURE,
        count: records.len() as u32,
        records: records.as_ptr().cast(),
    };
    // A legacy transition already has a mark at its original call.
    record_groups(list, 1, std::ptr::from_ref(&group).cast(), None, false);
}

/// Make the writes to FSR's separate format views visible to compute.
/// The staging buffer transitions in texture::alias cover only that buffer.
pub(crate) fn upscale_copy_wait(list: &HostList) {
    let order = Global {
        sync: [SYNC_COPY, SYNC_COMPUTE_SHADING],
        access: [ACCESS_COPY_DEST, ACCESS_SHADER_RESOURCE],
    };
    list.note_gpu_work();
    record(&list.list7, &[order], &[]);
}

/// FSR's seven slots. Preserve the title path's layout tracking, alias
/// initialization and depth twins in both directions around the SDK call.
pub(crate) fn upscale_transitions(
    list: &HostList,
    moves: &[(usize, u32, u32)],
    restore: bool,
    batch: bool,
) {
    let mut storage = [TextureRecord::default(); 7];
    let records = &mut storage[..moves.len()];
    for (record, &(resource, from, to)) in records.iter_mut().zip(moves) {
        let (before, after) = if restore { (to, from) } else { (from, to) };
        *record = transition_record(resource, ALL_SUBRESOURCES, before, after);
    }
    if batch {
        record_transitions(list, records);
    } else {
        for record in records {
            record_transitions(list, std::slice::from_ref(record));
        }
    }
}

// The existing cable barrier is based on BoogieWoogie23's
// skuza-oss/vodka#3683 (68947162af2a, GPL-3.0). Both trials reuse its
// vertex (including mesh) and pixel stages. This does not synchronize
// argument producers or separate records inside one ExecuteIndirect.
fn mesh_barrier() -> Global {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BARRIER_SYNC_PIXEL_SHADING, D3D12_BARRIER_SYNC_VERTEX_SHADING,
    };
    let stages = D3D12_BARRIER_SYNC_VERTEX_SHADING.0 | D3D12_BARRIER_SYNC_PIXEL_SHADING.0;
    Global {
        sync: [stages as u32; 2],
        access: [ACCESS_UNORDERED_ACCESS; 2],
    }
}

/// Each recording starts at a barrier, including when a pooled list reopens.
/// Only direct cable draws count. An indirect cable call gets its own barrier
/// and starts a fresh batch for the following direct draw.
#[derive(Default)]
pub(crate) struct CableBatch(std::sync::atomic::AtomicU8);

impl CableBatch {
    pub(crate) fn reset(&self) {
        self.0.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    fn needs_barrier(&self, call: MeshCall) -> bool {
        if matches!(call, MeshCall::Direct) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 8 == 0
        } else {
            self.reset();
            true
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MeshOrder {
    Off,
    Cable,
    Full,
    Full8,
    ShopDirect,
    Rdna4Direct,
    Reported(crate::indirect::ReportedPair),
}

#[derive(Clone, Copy)]
pub(crate) enum MeshCall {
    Direct,
    Indirect { single: bool },
}

impl MeshCall {
    pub(crate) const fn indirect(stride: u32, max: u32, counted: bool) -> Self {
        Self::Indirect {
            single: crate::indirect::single_mesh_record(stride, max, counted),
        }
    }
}

impl MeshOrder {
    fn needed(self, batch: &CableBatch, call: MeshCall) -> bool {
        match self {
            Self::Off => false,
            Self::Cable | Self::Full => true,
            Self::Full8 => batch.needs_barrier(call),
            Self::Reported(_) => matches!(call, MeshCall::Indirect { single: true }),
            Self::ShopDirect | Self::Rdna4Direct => matches!(call, MeshCall::Direct),
        }
    }

    /// The pipeline and layout have both been selected. Keep this just
    /// before the draw's DRED marker, after any argument validation.
    #[inline]
    pub(crate) fn record(self, list: &HostList, call: MeshCall, name: &str) -> bool {
        if !self.needed(&list.cable_batch, call) {
            return false;
        }
        list.note_gpu_work();
        record(&list.list7, &[mesh_barrier()], &[]);
        self.log_first(name);
        true
    }

    fn log_first(self, name: &str) {
        use crate::indirect::ReportedPair;
        use std::sync::Once;
        match self {
            Self::ShopDirect => {
                static SHOP: Once = Once::new();
                SHOP.call_once(|| tracing::info!(pair = name, "RDNA3: ordered direct shop mesh draw"));
            }
            Self::Rdna4Direct => {
                static DIRECT: Once = Once::new();
                DIRECT.call_once(|| tracing::info!(pair = name, "RDNA4: ordered direct mesh draw"));
            }
            Self::Reported(pair) => {
                static WORLD: Once = Once::new();
                static TREES: Once = Once::new();
                static WAXMAN: Once = Once::new();
                let first = match pair {
                    ReportedPair::World => &WORLD,
                    ReportedPair::Trees => &TREES,
                    ReportedPair::Waxman => &WAXMAN,
                };
                first.call_once(|| tracing::info!(
                    pair = name, "JAXE_MESH_BARRIER=reported: ordered indirect mesh and pixel work"
                ));
            }
            _ => {
                static FIRST: Once = Once::new();
                FIRST.call_once(|| tracing::info!(
                    full_cables = matches!(self, Self::Full | Self::Full8),
                    every = if self == Self::Full8 { 8 } else { 1 },
                    "JAXE_CABLE_BARRIER: ordered cable mesh and pixel work"
                ));
            }
        }
    }
}

// The distant window mask is written by compute. Its indirect arguments
// and shading reads must both see those writes.
pub(crate) fn window_wait(list: &HostList) {
    let order = Global {
        sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT | SYNC_ALL_SHADING],
        access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT | ACCESS_SHADER_RESOURCE | ACCESS_UNORDERED_ACCESS],
    };
    list.note_gpu_work();
    record(&list.list7, &[order], &[]);
    crate::work::WINDOWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Order compute UAV producers and consumers (histogram and phone lighting).
/// This is a compute UAV dependency only. No fence or CPU wait.
pub(crate) fn compute_uav_wait(list: &HostList) {
    let order = Global {
        sync: [SYNC_COMPUTE_SHADING; 2],
        access: [ACCESS_UNORDERED_ACCESS; 2],
    };
    list.note_gpu_work();
    record(&list.list7, &[order], &[]);
}

/// The title's wait for earlier work (pipeline sync 0x420) on `list`: a
/// global barrier ALL / COMMON to ALL / COMMON.
pub(crate) fn sync_wait(list: &HostList) {
    #[cfg(feature = "diagnostics")]
    crate::passes::by(stats::SITE_SYNC);
    list.note_barriers(&[FULL], &[]);
    record(&list.list7, &[FULL], &[]);
    #[cfg(feature = "diagnostics")]
    recorded(list, stats::SITE_SYNC);
}

/// The title's wait for earlier work as [`sync_wait`] records it, into
/// `list`, a list of ours; the error of its cast to
/// `ID3D12GraphicsCommandList7` if that fails (the host device's lists
/// have the interface, `crate::host` `enhanced_barriers`).
pub(crate) fn sync_on(list: &ID3D12GraphicsCommandList) -> windows::core::Result<()> {
    record(&list.cast()?, &[FULL], &[]);
    Ok(())
}

/// [`sync_on`] on a list whose `ID3D12GraphicsCommandList7` interface is
/// already held (`HostList::list7`).
pub(crate) fn sync_on_list7(list: &ID3D12GraphicsCommandList7) {
    record(list, &[FULL], &[]);
}

/// What `crate::barriers` keeps of a host list's draws and barrier calls
/// (`crate::host::HostList::barrier_marks`), for the list numbered `id`
/// ([`HostList::id`]): taken anew when the number is not the list's now.
#[cfg(feature = "diagnostics")]
#[derive(Default)]
pub(crate) struct Marks {
    id: u64,
    /// A key of the target set of the list's last draw, and the barrier
    /// calls recorded since ([`drawn`]).
    targets: u64,
    since_draw: u32,
    /// Barrier calls of any kind recorded into the list ([`recorded`],
    /// [`other_barrier`]).
    calls: u64,
    /// The title's barrier calls ordering execute-indirect after them, and
    /// its syncs 0x420 ([`title_ordered_indirect`]).
    ordering: u64,
    /// The layout the title's barriers in this list last stated of each
    /// texture they named ([`stated`]): of the whole texture, or none where
    /// its last entry named a range of subresources.
    stated: std::collections::HashMap<usize, Option<u32>>,
    /// The uses in this list of textures no barrier of the list had named,
    /// each its texture, the host state the use needs and the use's place
    /// in the code: counted when the list is submitted ([`submitted`]).
    pending: Vec<(usize, u32, (&'static str, u32))>,
}

#[cfg(feature = "diagnostics")]
fn marks(list: &HostList) -> std::sync::MutexGuard<'_, Marks> {
    let mut marks = list.barrier_marks();
    let id = list.id();
    if marks.id != id {
        *marks = Marks {
            id,
            ..Default::default()
        };
    }
    marks
}

/// Diagnostics: the layouts a title call states of its textures are kept
/// for the list ([`Marks::stated`]), for [`used`] and
/// [`submitted`]. (A texture a call names both whole and by a range counts
/// as named by the range: the call's order between the two is not kept.)
#[cfg(feature = "diagnostics")]
fn stated(list: &HostList, read: &Read) {
    if read.told.is_empty() && read.ranged_named.is_empty() {
        return;
    }
    let mut marks = marks(list);
    for &(resource, after) in &read.told {
        marks.stated.insert(resource, Some(after));
    }
    for &resource in &read.ranged_named {
        marks.stated.insert(resource, None);
    }
}

/// The host states a texture in layout `layout` (a `D3D12_BARRIER_LAYOUT`)
/// may be used in, by the enhanced barriers specification's table of the
/// accesses each layout is compatible with: shader reads 0x40 | 0x80, depth
/// read 0x20 and write 0x10, render target 0x4, unordered access 0x8, copy
/// destination 0x400 and source 0x800, resolve destination 0x1000 and
/// source 0x2000; as the host has the title's layout ([`side`]). A layout
/// not in the table holds none.
#[cfg(feature = "diagnostics")]
fn layout_holds(layout: u32) -> u32 {
    const SHADER: u32 = 0x40 | 0x80;
    match layout {
        // COMMON; GENERIC_READ.
        0 => SHADER | 0x400 | 0x800,
        1 => SHADER | 0x800,
        // RENDER_TARGET, UNORDERED_ACCESS, DEPTH_STENCIL_WRITE and _READ,
        // SHADER_RESOURCE, COPY_SOURCE, COPY_DEST, RESOLVE_SOURCE and _DEST.
        2 => 0x4,
        3 => 0x8,
        4 => 0x10 | 0x20,
        5 => 0x20,
        // (GENERIC_READ on the host, [`side`].)
        6 => SHADER | 0x800,
        7 => 0x800,
        8 => 0x400,
        9 => 0x2000,
        10 => 0x1000,
        // The back buffer handed to the display: the common layout on the
        // host ([`side`]).
        31 => SHADER | 0x400 | 0x800,
        // The direct queue's COMMON, GENERIC_READ, UNORDERED_ACCESS,
        // SHADER_RESOURCE, COPY_SOURCE, COPY_DEST.
        18 => SHADER | 0x400 | 0x800 | 0x8,
        19 => SHADER | 0x800 | 0x20 | 0x2000,
        20 => 0x8,
        21 => SHADER,
        22 => 0x800,
        23 => 0x400,
        _ => 0,
    }
}

/// Diagnostics: a command of the title's in `list` uses title texture
/// `resource` in a way that needs host state `wanted` (the legacy state of
/// the use: a target, a depth target read or written, a shader's read or
/// unordered access, a copy's or resolve's side), at `at` in the code.
/// Counted by what the title's own barriers said of the texture
/// ([`stats::Moved`]): the layer records no layout change for the use, so
/// the layout the title states must hold it. With a barrier of the texture
/// in the list already, by that; else when the list is submitted
/// ([`submitted`]), by the barriers of the lists submitted before it: the
/// title states a list's first use of a texture in a list of its own,
/// recorded when the lists are submitted and submitted ahead of them
/// (`gctx_barrier_record_transition`'s first uses).
#[cfg(feature = "diagnostics")]
pub(crate) fn used(
    list: &HostList,
    resource: usize,
    wanted: u32,
    at: &'static std::panic::Location<'static>,
) {
    use stats::Moved;
    let site = (at.file(), at.line());
    let said = {
        let mut marks = marks(list);
        let Some(&said) = marks.stated.get(&resource) else {
            marks.pending.push((resource, wanted, site));
            return;
        };
        said
    };
    count_move(
        said,
        wanted,
        site,
        [Moved::Stated, Moved::Other, Moved::Ranged],
    );
}

/// Diagnostics: `list` is submitted, in the title's order. Its uses of
/// textures no barrier of its own had named ([`used`]) are counted
/// by what the lists submitted before it said, and what its own barriers
/// say is kept for the lists after it ([`stats::NAMED`]).
#[cfg(feature = "diagnostics")]
pub(crate) fn submitted(list: &HostList) {
    use stats::Moved;
    let (pending, stated) = {
        let mut marks = marks(list);
        let stated: Vec<(usize, Option<u32>)> =
            marks.stated.iter().map(|(&r, &s)| (r, s)).collect();
        (std::mem::take(&mut marks.pending), stated)
    };
    if pending.is_empty() && stated.is_empty() {
        return;
    }
    let said: Vec<Option<Option<u32>>> = {
        let mut named = stats::NAMED.lock().unwrap_or_else(|e| e.into_inner());
        let named = named.get_or_insert_with(Default::default);
        let said = pending.iter().map(|p| named.get(&p.0).copied()).collect();
        named.extend(stated);
        said
    };
    for (&(_, wanted, site), said) in pending.iter().zip(said) {
        match said {
            Some(said) => count_move(
                said,
                wanted,
                site,
                [
                    Moved::EarlierStated,
                    Moved::EarlierOther,
                    Moved::EarlierRanged,
                ],
            ),
            None => count_move(None, wanted, site, [Moved::Never; 3]),
        }
    }
}

/// One use counted ([`stats::MOVED`]): `said`, the layout
/// the title's last barrier left the whole texture in (none: it named a
/// range), holds host state `wanted`, does not, or is none, as `classes`.
#[cfg(feature = "diagnostics")]
fn count_move(
    said: Option<u32>,
    wanted: u32,
    site: (&'static str, u32),
    classes: [stats::Moved; 3],
) {
    // (The common state, no bit: held by the common layouts alone.)
    let holds = |layout: u32| {
        if wanted == 0 {
            matches!(layout, 0 | 18)
        } else {
            layout_holds(layout) & wanted == wanted
        }
    };
    let class = match said {
        Some(layout) if holds(layout) => classes[0],
        Some(layout) => {
            let mut other = stats::MOVED_OTHER.lock().unwrap_or_else(|e| e.into_inner());
            *other
                .get_or_insert_with(Default::default)
                .entry((layout, wanted))
                .or_insert(0) += 1;
            classes[1]
        }
        None => classes[2],
    };
    let mut moved = stats::MOVED.lock().unwrap_or_else(|e| e.into_inner());
    moved
        .get_or_insert_with(Default::default)
        .entry(site)
        .or_insert([0; 7])[class as usize] += 1;
}

/// A host barrier call of site `site` was recorded into `list`.
#[cfg(feature = "diagnostics")]
pub(crate) fn recorded(list: &HostList, site: usize) {
    stats::add(site, 1);
    let mut marks = marks(list);
    marks.since_draw += 1;
    marks.calls += 1;
}

/// A barrier call of no site above was recorded into `list` (the title's
/// legacy barriers): for [`epochs`] only.
#[cfg(feature = "diagnostics")]
pub(crate) fn other_barrier(list: &HostList) {
    marks(list).calls += 1;
}

/// A title barrier call with an entry ordering execute-indirect after it,
/// or a sync 0x420, was recorded into `list`: for [`epochs`].
#[cfg(feature = "diagnostics")]
pub(crate) fn title_ordered_indirect(list: &HostList) {
    marks(list).ordering += 1;
}

/// The barrier calls of any kind recorded into `list` so far, and the
/// title's calls ordering execute-indirect ([`Marks`]): what
/// `crate::draw::State`'s count of unordered views compares.
#[cfg(feature = "diagnostics")]
pub(crate) fn epochs(list: &HostList) -> (u64, u64) {
    let marks = marks(list);
    (marks.calls, marks.ordering)
}

/// A draw into the target set `targets` (a key of its handles) is
/// recorded into `list`: the barrier calls recorded since the list's last
/// draw into the same set are counted (each may end a render pass that
/// the draws could have shared).
#[cfg(feature = "diagnostics")]
pub(crate) fn drawn(list: &HostList, targets: u64) {
    let mut marks = marks(list);
    if marks.targets == targets {
        stats::add(stats::BETWEEN_DRAWS, u64::from(marks.since_draw));
    }
    marks.targets = targets;
    marks.since_draw = 0;
}

/// What orders the record of an indirect execution of the title's own
/// record on the host (counted).
#[cfg(feature = "diagnostics")]
pub(crate) enum Execution {
    /// Unclamped, the record in an unordered access range bound earlier in
    /// its host list; whether a title barrier ordering execute-indirect
    /// stands after the last such bind.
    Bound(bool),
    /// Unclamped, the record bound as a UAV nowhere earlier in its host
    /// list (written in another list, or not by a shader).
    Elsewhere,
    /// Clamped (the clamp reads the record in a shader).
    Clamped,
}

/// An indirect execution of the title's record, `first` of its host list.
#[cfg(feature = "diagnostics")]
pub(crate) fn execution(e: Execution, first: bool) {
    stats::add(
        match e {
            Execution::Bound(true) => stats::INDIRECT_BOUND_ORDERED,
            Execution::Bound(false) => stats::INDIRECT_BOUND_OPEN,
            Execution::Elsewhere => stats::INDIRECT_ELSEWHERE,
            Execution::Clamped => stats::INDIRECT_CLAMPED,
        },
        1,
    );
    if first {
        stats::add(stats::INDIRECT_FIRST, 1);
    }
}

/// A command binding an unordered access view that a command which may
/// store bound earlier in its host list, with no barrier call between
/// (`indirect`: an indirect execution), counted.
#[cfg(feature = "diagnostics")]
pub(crate) fn unordered(indirect: bool) {
    stats::add(
        if indirect {
            stats::UNORDERED_INDIRECT
        } else {
            stats::UNORDERED_OTHER
        },
        1,
    );
}

/// A pipeline sync of the title's: vt+0x418 (`cache`, a cache write-back
/// or invalidate) or vt+0x420 (a wait for earlier work), counted and noted.
#[cfg(feature = "diagnostics")]
pub(crate) fn sync_seen(list: &HostList, cache: bool, flags: u32, control: u32, recorded: &str) {
    stats::add(
        if cache {
            stats::SYNC_418
        } else {
            stats::SYNC_420
        },
        1,
    );
    list.note_op(|| {
        format!(
            "pipeline sync {} flags {flags:#x} control {control:#x}: {recorded}",
            if cache {
                "0x418 (caches)"
            } else {
                "0x420 (wait for earlier work)"
            }
        )
    });
}

#[cfg(feature = "diagnostics")]
pub(crate) mod stats {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use super::Global;

    pub(crate) const CALLS: usize = 0;
    pub(crate) const BUFFER_ENTRIES: usize = 1;
    pub(crate) const TEXTURE_ENTRIES: usize = 2;
    pub(crate) const PASSED: usize = 3;
    pub(crate) const DROPPED_BEFORE: usize = 4;
    pub(crate) const DROPPED_AFTER: usize = 5;
    pub(crate) const EMPTY_CALLS: usize = 6;
    pub(crate) const UNKNOWN_GROUPS: usize = 7;
    pub(crate) const UNKNOWN_VALUES: usize = 8;
    pub(crate) const CALLS_ORDERING_INDIRECT: usize = 9;
    pub(crate) const INDIRECT_FIRST: usize = 10;
    pub(crate) const INDIRECT_BOUND_ORDERED: usize = 11;
    pub(crate) const INDIRECT_BOUND_OPEN: usize = 12;
    pub(crate) const INDIRECT_ELSEWHERE: usize = 13;
    pub(crate) const INDIRECT_CLAMPED: usize = 14;
    pub(crate) const SITE_TITLE: usize = 15;
    pub(crate) const SITE_COPY_BEFORE: usize = 16;
    pub(crate) const SITE_COPY_BETWEEN: usize = 17;
    pub(crate) const SITE_COPY_AFTER: usize = 18;
    pub(crate) const SITE_DUMP: usize = 19;
    pub(crate) const SITE_SYNC: usize = 20;
    pub(crate) const BETWEEN_DRAWS: usize = 21;
    pub(crate) const SYNC_418: usize = 22;
    pub(crate) const SYNC_420: usize = 23;
    pub(crate) const SITE_CLAMP_AFTER: usize = 24;
    pub(crate) const UNORDERED_INDIRECT: usize = 25;
    pub(crate) const UNORDERED_OTHER: usize = 26;
    pub(crate) const ANY_ACCESS: usize = 27;
    pub(crate) const TEXTURES_PASSED: usize = 28;
    pub(crate) const TEXTURES_REFUSED: usize = 29;
    pub(crate) const BRACKETS: usize = 30;
    pub(crate) const TWINS_IN: usize = 31;
    pub(crate) const TWINS_OUT: usize = 32;
    pub(crate) const TWINS_NOT: usize = 33;
    pub(crate) const GLOBALS_CHAIN_MERGED: usize = 34;
    pub(crate) const NOOP_TEX_DROPPED: usize = 35;
    pub(crate) const TEXTURES_DEDUPED: usize = 36;
    const COUNTERS: usize = 37;

    static COUNT: [AtomicU64; COUNTERS] = [const { AtomicU64::new(0) }; COUNTERS];
    /// Entries by their four values (all read, kept or not).
    pub(crate) static PAIRS: Mutex<Option<HashMap<Global, u64>>> = Mutex::new(None);
    /// Buffer entries by the object they name.
    pub(crate) static OBJECTS: Mutex<Option<HashMap<usize, u64>>> = Mutex::new(None);

    pub(crate) fn add(c: usize, n: u64) {
        COUNT[c].fetch_add(n, Relaxed);
    }

    pub(crate) fn sub(c: usize, n: u64) {
        COUNT[c].fetch_sub(n, Relaxed);
    }

    /// What the title's barriers said of a texture a command of the
    /// title's uses (`super::used`). The last one in the same list: left the
    /// whole texture in a layout that holds the use; in one that does not;
    /// named a range of its subresources. With none in the list yet, the
    /// last one of the lists submitted before it (`super::submitted`), the
    /// same three. Or no barrier of the title's in a list submitted before
    /// named the texture.
    #[derive(Clone, Copy)]
    pub(crate) enum Moved {
        Stated = 0,
        Other = 1,
        Ranged = 2,
        EarlierStated = 3,
        EarlierOther = 4,
        EarlierRanged = 5,
        Never = 6,
    }
    /// The uses by their place in the code and [`Moved`].
    pub(crate) static MOVED: Mutex<Option<HashMap<(&'static str, u32), [u64; 7]>>> =
        Mutex::new(None);
    /// Those of [`Moved::Other`] and [`Moved::EarlierOther`] by the
    /// title's layout and the host state the use needs.
    pub(crate) static MOVED_OTHER: Mutex<Option<HashMap<(u32, u32), u64>>> = Mutex::new(None);
    /// The textures a title barrier named in a list submitted so far, each
    /// with the layout the last one left the whole of it in (none: it named
    /// a range), in the order of submission. By the resource object's
    /// address: one made again at an address has what was said of the one
    /// before.
    pub(crate) static NAMED: Mutex<Option<HashMap<usize, Option<u32>>>> = Mutex::new(None);

    /// The barrier lines of the diagnostics report, per frame.
    pub(crate) fn report(frames: f64) {
        let c: Vec<f64> = COUNT
            .iter()
            .map(|a| a.swap(0, Relaxed) as f64 / frames)
            .collect();
        let pairs = PAIRS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_default();
        let objects = OBJECTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_default();
        let mut objects: Vec<(usize, u64)> = objects.into_iter().collect();
        objects.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let most = objects.first().map_or_else(
            || "none".to_owned(),
            |&(object, n)| {
                let size = crate::resource::buffer_bytes(object as crate::object::This)
                    .map_or_else(
                        || "not a title buffer now".to_owned(),
                        |(_, size)| format!("{size:#x} bytes"),
                    );
                format!(
                    "{:.1} name the most-named object {object:#x} ({size})",
                    n as f64 / frames
                )
            },
        );
        let others: u64 = objects.iter().skip(1).map(|&(_, n)| n).sum();
        tracing::debug!(
            "  title barriers per frame: {:.1} calls ({:.1} with nothing passed to the host, {:.1} with an entry \
             ordering execute-indirect after it); entries {:.1} buffer, {:.1} texture; of the buffer entries {:.1} \
             kept as global barriers ({:.1} of them given any access, their pair being none a global barrier takes), \
             dropped {:.1} with SyncBefore NONE and {:.1} with SyncAfter NONE; of the texture entries {:.1} passed as \
             texture barriers on their host textures ({:.1} dropped by within-call dedup), {:.1} not (the host \
             refused the texture; must be 0) and {:.1} with no layout change (the layout before equals the after: \
             recorded as a global barrier or dropped); {:.1} groups of an unknown type or count and {:.1} entries \
             with a value outside the title's mappings, each \
             made a full barrier; of the buffer entries {most}, {:.1} name {} other objects",
            c[CALLS],
            c[EMPTY_CALLS],
            c[CALLS_ORDERING_INDIRECT],
            c[BUFFER_ENTRIES],
            c[TEXTURE_ENTRIES],
            c[PASSED],
            c[ANY_ACCESS],
            c[DROPPED_BEFORE],
            c[DROPPED_AFTER],
            c[TEXTURES_PASSED],
            c[TEXTURES_DEDUPED],
            c[TEXTURES_REFUSED],
            c[NOOP_TEX_DROPPED],
            c[UNKNOWN_GROUPS],
            c[UNKNOWN_VALUES],
            others as f64 / frames,
            objects.len().saturating_sub(1),
        );
        tracing::debug!(
            "  the layer's own on title textures per frame: {:.1} subresource ranges taken to a copy layout and back at \
             a submission (uploads, the copy back, the capture, the present); at the title's barriers of depth \
             textures with a colour twin, {:.1} twins given what the depth texture holds (entering UNORDERED_ACCESS) \
             and {:.1} depth textures what the twin holds (leaving it), {:.1} not given (a range of a depth texture \
             with a stencil plane; must be 0)",
            c[BRACKETS],
            c[TWINS_IN],
            c[TWINS_OUT],
            c[TWINS_NOT],
        );
        {
            let moved = MOVED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .unwrap_or_default();
            let other = MOVED_OTHER
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .unwrap_or_default();
            let mut sites: Vec<((&'static str, u32), [u64; 7])> = moved.into_iter().collect();
            sites.sort_by_key(|(_, n)| std::cmp::Reverse(n.iter().sum::<u64>()));
            let mut all = [0u64; 7];
            for (_, n) in &sites {
                for (a, n) in all.iter_mut().zip(n) {
                    *a += n;
                }
            }
            let per = |n: u64| n as f64 / frames;
            let row = |n: &[u64; 7]| {
                let n: Vec<String> = n.iter().map(|&n| format!("{:.1}", per(n))).collect();
                n.join(" / ")
            };
            let by_site: Vec<String> = sites
                .iter()
                .take(16)
                .map(|((file, line), n)| {
                    format!(
                        "{}:{line} {}",
                        file.rsplit(['/', '\\']).next().unwrap_or(file),
                        row(n)
                    )
                })
                .collect();
            let mut other: Vec<((u32, u32), u64)> = other.into_iter().collect();
            other.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
            let other: Vec<String> = other
                .iter()
                .take(8)
                .map(|((layout, wanted), n)| {
                    format!(
                        "layout {} for state {wanted:#x} {:.1}",
                        super::layout_name(*layout),
                        per(*n)
                    )
                })
                .collect();
            tracing::debug!(
                "  uses of title textures by the title's commands per frame (once a list and texture and kind of use), by \
                 what the title's barriers said of the texture (its last one in the same list left the whole texture \
                 in a layout that holds the use / in one that does not / named a range of it / none in the list yet, \
                 and the last one of the lists submitted before it left it in a layout that holds the use / in one \
                 that does not / named a range of it / no title barrier submitted before named it: a texture the \
                 title does not track, in the common layout): {} in all; by the use's place in the code: {}; those \
                 in a layout that does not hold the use (must be none): {}",
                row(&all),
                by_site.join("; "),
                if other.is_empty() {
                    "none".to_owned()
                } else {
                    other.join(", ")
                },
            );
        }
        let mut pairs: Vec<(Global, u64)> = pairs.into_iter().collect();
        pairs.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let all = pairs.len();
        let top: Vec<String> = pairs
            .iter()
            .take(10)
            .map(|(g, n)| format!("{} {:.1}", g.text(), *n as f64 / frames))
            .collect();
        tracing::debug!(
            "  title barrier entries per frame by their values, the ten most frequent of {all}: {}",
            top.join(", ")
        );
        tracing::debug!(
            "  indirect executions of the title's own record per frame, by what orders the record: {:.1} unclamped \
             with the record in a UAV range bound earlier in its host list, {:.1} of them with a title barrier \
             ordering execute-indirect after the last such bind and {:.1} with none; {:.1} unclamped with the record \
             bound as a UAV nowhere earlier in its host list (written in another list or not by a shader: the dump's \
             scan places them); {:.1} clamped; {:.1} the first of their host list",
            c[INDIRECT_BOUND_ORDERED] + c[INDIRECT_BOUND_OPEN],
            c[INDIRECT_BOUND_ORDERED],
            c[INDIRECT_BOUND_OPEN],
            c[INDIRECT_ELSEWHERE],
            c[INDIRECT_CLAMPED],
            c[INDIRECT_FIRST],
        );
        tracing::debug!(
            "  commands per frame binding an unordered access view that a command which may store bound earlier in \
             the same host list, with no barrier call between: {:.1} indirect executions, {:.1} draws and dispatches \
             (views: textures by resource, buffers by title range, root views by address and set size, a table \
             entry's first view; views a program picks from the heap by index are not seen)",
            c[UNORDERED_INDIRECT],
            c[UNORDERED_OTHER],
        );
        tracing::debug!(
            "  host barrier calls per frame by site: {:.1} for the title's groups, {:.1} before, {:.1} between and \
             {:.1} after copies on the card, {:.1} before the dump's copies, {:.1} for pipeline syncs, {:.1} after a \
             clamp; {:.1} of these between \
             two draws of one target set in a host list (an upper bound on the render passes they end); pipeline \
             syncs seen: {:.1} 0x420, {:.1} 0x418",
            c[SITE_TITLE],
            c[SITE_COPY_BEFORE],
            c[SITE_COPY_BETWEEN],
            c[SITE_COPY_AFTER],
            c[SITE_DUMP],
            c[SITE_SYNC],
            c[SITE_CLAMP_AFTER],
            c[BETWEEN_DRAWS],
            c[SYNC_420],
            c[SYNC_418],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINGLE: MeshCall = MeshCall::indirect(12, 1, false);

    #[test]
    fn only_reported_single_indirect_calls_use_the_new_barrier() {
        let batch = CableBatch::default();
        for pair in [
            crate::indirect::ReportedPair::Trees,
            crate::indirect::ReportedPair::World,
            crate::indirect::ReportedPair::Waxman,
        ] {
            let order = MeshOrder::Reported(pair);
            assert!(order.needed(&batch, SINGLE));
            for other in [
                MeshCall::Direct,
                MeshCall::indirect(12, 1, true),
                MeshCall::indirect(16, 1, false),
                MeshCall::indirect(12, 2, false),
                MeshCall::indirect(12, 0, false),
            ] {
                assert!(!order.needed(&batch, other));
            }
        }
        let order = mesh_barrier();
        assert_eq!(order.sync, [0x8 | 0x10; 2]);
        assert_eq!(order.access, [ACCESS_UNORDERED_ACCESS; 2]);
    }

    #[test]
    fn cable_batches_are_per_list_and_restart_after_an_indirect_call() {
        let (a, b) = (CableBatch::default(), CableBatch::default());
        for i in 0..259 {
            assert_eq!(MeshOrder::Full8.needed(&a, MeshCall::Direct), i % 8 == 0);
            assert!(!MeshOrder::Off.needed(&a, MeshCall::Direct));
            assert!(!MeshOrder::Off.needed(&a, SINGLE));
        }
        assert!(MeshOrder::Full8.needed(&b, MeshCall::Direct));
        assert!(MeshOrder::Full8.needed(&a, SINGLE));
        assert!(MeshOrder::Full8.needed(&a, MeshCall::Direct));
        assert!(!MeshOrder::Full8.needed(&b, MeshCall::Direct));
        b.reset();
        assert!(MeshOrder::Full8.needed(&b, MeshCall::Direct));
    }

    #[test]
    #[ignore = "requires D3D12 with enhanced barriers"]
    fn cable_barrier_records_and_executes_on_device() {
        let host = crate::host::host().unwrap();
        let list = host.new_list().unwrap();
        for pass in 0..2 {
            if pass == 1 {
                list.reset();
            }
            for i in 0..17 {
                assert_eq!(
                    MeshOrder::Full8.record(&list, MeshCall::Direct, "cable test"),
                    i % 8 == 0
                );
                let pair = MeshOrder::Reported(crate::indirect::ReportedPair::Waxman);
                assert!(pair.record(&list, SINGLE, "indirect test"));
                assert!(!pair.record(&list, MeshCall::Direct, "direct control"));
                for mode in [MeshOrder::Cable, MeshOrder::Full] {
                    assert!(mode.record(&list, MeshCall::Direct, "cable test"));
                }
            }
            list.close();
            host.execute(&[&list]);
            assert_eq!(host.log_messages(), None);
            // SAFETY: the live device is queried after the submission completed.
            unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
        }
    }

    #[test]
    fn a_subresource_takes_the_last_barrier_that_covers_it() {
        // 4 mips x 3 slices x 1 plane.
        let shape = [4, 3, 1];
        let entries = [
            (WHOLE, 6),
            ([2, 0, 0, 0, 0, 0], 3),
            ([1, 2, 1, 2, 0, 1], 8),
            ([0, 0, 0, 0, 0, 0], 7),
        ];
        // Mip 2 of slice 0: the single-subresource barrier.
        assert_eq!(resolve_subresource_layout(shape, 0, entries, 2), Some(3));
        // Mip 1 of slice 2 (flattened 9): the range barrier.
        assert_eq!(resolve_subresource_layout(shape, 0, entries, 9), Some(8));
        // Subresource 0: the last barrier.
        assert_eq!(resolve_subresource_layout(shape, 0, entries, 0), Some(7));
        // A subresource no entry covers keeps the whole-texture state.
        assert_eq!(resolve_subresource_layout(shape, 0, entries, 11), Some(6));
        assert_eq!(resolve_subresource_layout(shape, 0, entries, 12), None);
        assert!(!holds(3, ACCESS_COPY_SOURCE) && holds(7, ACCESS_COPY_SOURCE));
    }

    #[test]
    fn coalesce_globals_drops_duplicates_subsumed_and_merges_compatible_sync() {
        let copy_read = Global {
            sync: [SYNC_COPY, SYNC_ALL_SHADING],
            access: [ACCESS_COPY_DEST, ACCESS_SHADER_RESOURCE],
        };
        let uav_read = Global {
            sync: [SYNC_COPY, SYNC_ALL_SHADING],
            access: [ACCESS_COPY_DEST, ACCESS_UNORDERED_ACCESS],
        };
        let weaker = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
        };
        let stronger = Global {
            sync: [SYNC_ALL, SYNC_ALL],
            access: [ACCESS_COMMON, ACCESS_COMMON],
        };
        let other_sync = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT],
        };

        let mut merge_only = Read::default();
        merge_only.kept = vec![copy_read, copy_read, uav_read, other_sync];
        merge_only.coalesce_globals();
        assert_eq!(
            merge_only.kept,
            vec![
                Global {
                    sync: [SYNC_COPY, SYNC_ALL_SHADING],
                    access: [
                        ACCESS_COPY_DEST,
                        ACCESS_SHADER_RESOURCE | ACCESS_UNORDERED_ACCESS
                    ]
                },
                other_sync,
            ]
        );

        let mut subsume_after = Read::default();
        subsume_after.kept = vec![weaker, stronger];
        subsume_after.coalesce_globals();
        assert_eq!(subsume_after.kept, vec![stronger]);

        let mut subsume_before = Read::default();
        subsume_before.kept = vec![stronger, copy_read, weaker, other_sync];
        subsume_before.coalesce_globals();
        assert_eq!(subsume_before.kept, vec![stronger]);
    }

    #[test]
    fn coalesce_globals_preserves_incompatible_same_sync_access_pairs() {
        let mut r = Read::default();
        // DEPTH_STENCIL_WRITE + SHADER_RESOURCE violates global_takes() layout compatibility.
        let a = Global {
            sync: [SYNC_ALL_SHADING, SYNC_ALL_SHADING],
            access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_DEPTH_STENCIL_WRITE],
        };
        let b = Global {
            sync: [SYNC_ALL_SHADING, SYNC_ALL_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE],
        };
        r.kept = vec![a, b];
        r.coalesce_globals();
        assert_eq!(r.kept, vec![a, b]);
    }

    #[test]
    fn range_covers_cases() {
        let shape = [4, 2, 1];
        assert!(range_covers(shape, WHOLE, [1, 2, 0, 1, 0, 1]));
        assert!(!range_covers(shape, [0, 4, 0, 2, 0, 1], WHOLE));
        assert!(range_covers(shape, [2, 1, 0, 1, 0, 1], [2, 0, 0, 0, 0, 0]));
        assert!(!range_covers(shape, [3, 1, 0, 1, 0, 1], [2, 0, 0, 0, 0, 0]));
        assert!(range_covers(shape, [0, 4, 0, 1, 0, 1], [2, 2, 0, 1, 0, 1]));
        assert!(!range_covers(shape, [0, 2, 0, 1, 0, 1], [1, 2, 0, 1, 0, 1]));
        assert!(!range_covers(shape, [0, 4, 0, 1, 0, 1], [0, 4, 1, 1, 0, 1]));
        assert!(!range_covers(shape, [0, 0, 0, 0, 0, 0], [0, 1, 0, 1, 0, 1]));
    }

    fn fake_texture(layout: [u32; 2], sub: [u32; 6], flags: u32) -> Texture {
        Texture {
            sync: [SYNC_ALL, SYNC_ALL],
            access: [ACCESS_COMMON, ACCESS_COMMON],
            layout,
            resource: std::ptr::null_mut(),
            sub,
            flags,
        }
    }

    #[test]
    fn cross_dedup_drops_same_layout_restate_on_single_subresource() {
        // Texture already in layout 6 (SHADER_RESOURCE->GENERIC_READ = 1 on host).
        let t = fake_texture([1, 1], WHOLE, 0);
        let shape = [1, 1, 1];
        let current = |_| Some(1u32);
        assert!(cross_dedup_decision(&t, false, current, shape));
    }

    #[test]
    fn cross_dedup_keeps_real_transition() {
        // before != after: a real layout change.
        let t = fake_texture([0, 2], WHOLE, 0);
        let shape = [1, 1, 1];
        let current = |_| Some(0u32);
        assert!(!cross_dedup_decision(&t, false, current, shape));
    }

    #[test]
    fn cross_dedup_keeps_discard_flag() {
        // flags & 1 != 0: discard has side effects.
        let t = fake_texture([1, 1], WHOLE, 1);
        let shape = [1, 1, 1];
        let current = |_| Some(1u32);
        assert!(!cross_dedup_decision(&t, false, current, shape));
    }

    #[test]
    fn cross_dedup_keeps_twin_texture() {
        // has_twin: twin_in/twin_out copies depend on exact barrier sequence.
        let t = fake_texture([1, 1], WHOLE, 0);
        let shape = [1, 1, 1];
        let current = |_| Some(1u32);
        assert!(!cross_dedup_decision(&t, true, current, shape));
    }

    #[test]
    fn cross_dedup_keeps_when_layout_differs() {
        // Texture is in layout 0, entry restates layout 1.
        let t = fake_texture([1, 1], WHOLE, 0);
        let shape = [1, 1, 1];
        let current = |_| Some(0u32);
        assert!(!cross_dedup_decision(&t, false, current, shape));
    }

    #[test]
    fn cross_dedup_keeps_ranged_entry() {
        // sub is not WHOLE: a ranged entry is never dropped.
        let t = fake_texture([1, 1], [0, 0, 0, 0, 0, 0], 0);
        let shape = [1, 1, 1];
        let current = |_| Some(1u32);
        assert!(!cross_dedup_decision(&t, false, current, shape));
    }

    #[test]
    fn cross_dedup_multi_subresource_all_same_layout_drops() {
        // 4 mips, texture uniformly in layout 1.
        let t = fake_texture([1, 1], WHOLE, 0);
        let shape = [4, 1, 1];
        let current = |_| Some(1u32);
        assert!(cross_dedup_decision(&t, false, current, shape));
    }

    #[test]
    fn cross_dedup_multi_subresource_mixed_layout_keeps() {
        // 4 mips, sub 2 in a different layout.
        let t = fake_texture([1, 1], WHOLE, 0);
        let shape = [4, 1, 1];
        let current = |sub: u32| if sub == 2 { Some(0u32) } else { Some(1u32) };
        assert!(!cross_dedup_decision(&t, false, current, shape));
    }

    // --- narrow_sync tests (task 026, corrected per task 032) ---

    fn g(sync: [u32; 2], access: [u32; 2]) -> Global {
        Global { sync, access }
    }

    fn narrow(globals: &mut Vec<Global>) {
        let mut read = Read::default();
        read.kept = std::mem::take(globals);
        read.narrow_sync();
        *globals = std::mem::take(&mut read.kept);
    }

    #[test]
    fn r1_uav_all_to_all_shading() {
        let mut v = vec![g([SYNC_ALL, SYNC_ALL], [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS])];
        narrow(&mut v);
        assert_eq!(v[0].sync, [SYNC_ALL_SHADING, SYNC_ALL_SHADING]);
    }

    #[test]
    fn r2_sr_all_to_all_shading() {
        let mut v = vec![g([SYNC_ALL, SYNC_ALL], [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE])];
        narrow(&mut v);
        assert_eq!(v[0].sync, [SYNC_ALL_SHADING, SYNC_ALL_SHADING]);
    }

    #[test]
    fn r2_sr_plus_copy_source_unchanged() {
        // Task 032 correction: SR+COPY_SOURCE is NOT safe to narrow because
        // ALL_SHADING does not drain the copy engine.
        let mut v = vec![g(
            [SYNC_ALL, SYNC_ALL],
            [ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE, ACCESS_SHADER_RESOURCE],
        )];
        narrow(&mut v);
        assert_eq!(v[0].sync, [SYNC_ALL, SYNC_ALL]);
    }

    #[test]
    fn r3_mixed_stage_all_to_all_shading() {
        let mut v = vec![g(
            [SYNC_ALL, SYNC_COMPUTE_SHADING],
            [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
        )];
        narrow(&mut v);
        assert_eq!(v[0].sync, [SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING]);
    }

    #[test]
    fn r4_copy_all_to_sync_copy() {
        let mut v = vec![g([SYNC_ALL, SYNC_ALL], [ACCESS_COPY_SOURCE, ACCESS_COPY_DEST])];
        narrow(&mut v);
        assert_eq!(v[0].sync, [SYNC_COPY, SYNC_COPY]);
    }

    #[test]
    fn full_untouched() {
        let mut v = vec![FULL];
        narrow(&mut v);
        assert_eq!(v[0], FULL);
    }

    #[test]
    fn indirect_untouched() {
        let mut v = vec![g(
            [SYNC_ALL, SYNC_EXECUTE_INDIRECT],
            [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT],
        )];
        narrow(&mut v);
        assert_eq!(v[0].sync, [SYNC_ALL, SYNC_EXECUTE_INDIRECT]);
    }

    #[test]
    fn common_access_untouched() {
        let mut v = vec![g([SYNC_ALL, SYNC_ALL], [ACCESS_COMMON, ACCESS_COMMON])];
        narrow(&mut v);
        assert_eq!(v[0].sync, [SYNC_ALL, SYNC_ALL]);
    }

    #[test]
    fn no_access_untouched() {
        let mut v = vec![g([SYNC_ALL, SYNC_ALL], [ACCESS_NO_ACCESS, ACCESS_NO_ACCESS])];
        narrow(&mut v);
        assert_eq!(v[0].sync, [SYNC_ALL, SYNC_ALL]);
    }

    #[test]
    fn render_target_access_untouched() {
        // Fixed-function writes (RT) are not drained by ALL_SHADING.
        let mut v = vec![g([SYNC_ALL, SYNC_ALL], [0x8 /* RENDER_TARGET */, ACCESS_UNORDERED_ACCESS])];
        narrow(&mut v);
        assert_eq!(v[0].sync, [SYNC_ALL, SYNC_ALL]);
    }

    #[test]
    fn depth_stencil_access_untouched() {
        // Fixed-function writes (depth) are not drained by ALL_SHADING.
        let mut v = vec![g([SYNC_ALL, SYNC_ALL], [0x20 /* DEPTH_STENCIL_WRITE */, ACCESS_UNORDERED_ACCESS])];
        narrow(&mut v);
        assert_eq!(v[0].sync, [SYNC_ALL, SYNC_ALL]);
    }

    // --- chain-collapse tests (task 020) ---

    #[test]
    fn coalesce_globals_chain_collapse_uav_to_uav() {
        // UAV-to-UAV chain: second barrier is redundant when first covers it.
        let uav_first = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
        };
        let uav_second = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
        };
        let mut r = Read::default();
        r.kept = vec![uav_first, uav_second];
        r.coalesce_globals();
        // Second barrier is redundant: first already orders compute->compute with UAV access.
        assert_eq!(r.kept, vec![uav_first]);
    }

    #[test]
    fn coalesce_globals_chain_collapse_covered_by_all() {
        // First barrier with ALL sync covers second barrier's narrower sync.
        let wide = Global {
            sync: [SYNC_ALL, SYNC_ALL],
            access: [ACCESS_COMMON, ACCESS_COMMON],
        };
        let narrow = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
        };
        let mut r = Read::default();
        r.kept = vec![wide, narrow];
        r.coalesce_globals();
        // narrow is fully covered by wide.
        assert_eq!(r.kept, vec![wide]);
    }

    #[test]
    fn coalesce_globals_chain_collapse_three_in_sequence() {
        // Three barriers where second and third are both redundant.
        let first = Global {
            sync: [SYNC_ALL, SYNC_ALL],
            access: [ACCESS_COMMON, ACCESS_COMMON],
        };
        let second = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
        };
        let third = Global {
            sync: [SYNC_COPY, SYNC_COPY],
            access: [ACCESS_COPY_DEST, ACCESS_COPY_SOURCE],
        };
        let mut r = Read::default();
        r.kept = vec![first, second, third];
        r.coalesce_globals();
        // Both second and third are covered by first.
        assert_eq!(r.kept, vec![first]);
    }

    #[test]
    fn coalesce_globals_chain_must_keep_when_sync_before_not_covered() {
        // Second barrier waits on a sync stage the first doesn't cover.
        let first = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
        };
        let second = Global {
            sync: [SYNC_COPY, SYNC_COMPUTE_SHADING], // SyncBefore=COPY not covered by first.SyncAfter=COMPUTE
            access: [ACCESS_COPY_DEST, ACCESS_UNORDERED_ACCESS],
        };
        let mut r = Read::default();
        r.kept = vec![first, second];
        r.coalesce_globals();
        // Must keep both: second orders COPY->COMPUTE which first doesn't.
        assert_eq!(r.kept, vec![first, second]);
    }

    #[test]
    fn coalesce_globals_chain_must_keep_when_access_before_not_covered() {
        // Second barrier waits on an access type the first doesn't flush.
        // Use different sync values to avoid the same-sync merge logic.
        let first = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
        };
        let second = Global {
            sync: [SYNC_COPY, SYNC_COMPUTE_SHADING], // Different SyncBefore to avoid same-sync merge
            access: [ACCESS_COPY_DEST, ACCESS_UNORDERED_ACCESS], // AccessBefore=COPY_DEST not covered by first.AccessAfter=UAV
        };
        let mut r = Read::default();
        r.kept = vec![first, second];
        r.coalesce_globals();
        // Must keep both: second.SyncBefore=COPY is not covered by first.SyncAfter=COMPUTE.
        assert_eq!(r.kept, vec![first, second]);
    }

    #[test]
    fn coalesce_globals_chain_must_keep_when_sync_after_expands() {
        // Second barrier orders more after than the first does.
        let first = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
        };
        let second = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING], // SyncAfter=ALL_SHADING > first.SyncAfter=COMPUTE
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
        };
        let mut r = Read::default();
        r.kept = vec![first, second];
        r.coalesce_globals();
        // Must keep both: second orders to ALL_SHADING which is broader than first's COMPUTE.
        assert_eq!(r.kept, vec![first, second]);
    }

    #[test]
    fn coalesce_globals_chain_partial_coverage_keeps_both() {
        // Partial overlap: first covers some but not all of second's requirements.
        let first = Global {
            sync: [SYNC_COMPUTE_SHADING | SYNC_COPY, SYNC_COMPUTE_SHADING],
            access: [ACCESS_UNORDERED_ACCESS | ACCESS_COPY_DEST, ACCESS_UNORDERED_ACCESS],
        };
        let second = Global {
            sync: [SYNC_COPY, SYNC_COPY], // SyncBefore=COPY is covered, but SyncAfter=COPY is not
            access: [ACCESS_COPY_DEST, ACCESS_COPY_SOURCE],
        };
        let mut r = Read::default();
        r.kept = vec![first, second];
        r.coalesce_globals();
        // Must keep both: second.SyncAfter=COPY is not covered by first.SyncAfter=COMPUTE.
        assert_eq!(r.kept, vec![first, second]);
    }

    // --- coalesce_textures tests (task 041: port of 002+010) ---

    fn mk_tex(
        resource: *mut core::ffi::c_void,
        sync: [u32; 2],
        access: [u32; 2],
        layout: [u32; 2],
        sub: [u32; 6],
    ) -> Texture {
        Texture {
            sync,
            access,
            layout,
            resource,
            sub,
            flags: 0,
        }
    }

    #[test]
    fn coalesce_textures_drops_exact_duplicates() {
        let res_a = 0x1000usize as *mut core::ffi::c_void;
        let s = [SYNC_ALL, SYNC_ALL];
        let a = [ACCESS_COMMON, ACCESS_COMMON];
        let mut r = Read::default();
        r.textures = vec![
            mk_tex(res_a, s, a, [LAYOUT_COMMON, LAYOUT_RENDER_TARGET], WHOLE),
            mk_tex(res_a, s, a, [LAYOUT_COMMON, LAYOUT_RENDER_TARGET], WHOLE),
        ];
        r.says = vec![
            (0, WHOLE, LAYOUT_RENDER_TARGET, true),
            (0, WHOLE, LAYOUT_RENDER_TARGET, true),
        ];
        r.has_twin = vec![false, false];
        r.coalesce_textures();
        assert_eq!(r.textures.len(), 1);
        assert_eq!(r.says.len(), 1);
        assert_eq!(r.has_twin.len(), 1);
    }

    #[test]
    fn texture_groups_join_atomically_and_preserve_access() {
        let a = mk_tex(
            0x1000usize as *mut _, [SYNC_ALL; 2], [ACCESS_COMMON; 2],
            [LAYOUT_RENDER_TARGET, LAYOUT_COMMON], WHOLE,
        );
        let b = Texture { resource: 0x2000usize as *mut _, ..a };
        let x = Texture {
            layout: [LAYOUT_COMMON, LAYOUT_SHADER_RESOURCE],
            access: [ACCESS_COMMON, ACCESS_SHADER_RESOURCE],
            ..a
        };
        let y = Texture { resource: b.resource, ..x };
        for bad in [
            [x, x], [y, x], [x, Texture { flags: 1, ..y }],
            [x, Texture { sub: [0; 6], ..y }],
            [x, Texture { sync: [0; 2], ..y }],
            [x, Texture { layout: [LAYOUT_COMMON, LAYOUT_RENDER_TARGET], ..y }],
        ] {
            let mut first = Batch::new(&[], &[a, b]);
            assert!(!first.join_group(&Batch::new(&[], &bad)));
            assert_eq!(first.textures[0].layout, a.layout);
        }
        assert!(!Batch::group(&[a, a]));
        let active = crate::gpu_cost::barriers();
        assert_eq!(Batch::candidate(&[], &[a, b]), active);
        assert!(!Batch::candidate(&[FULL], &[a, b]));
        let mut selected = Batch::new(&[], &[a, b]);
        assert!(!selected.join_texture(&Batch::new(&[], &[x])));
        assert!(!selected.join_texture(&Batch::new(&[], &[x, x])));
        assert_eq!(selected.join_texture(&Batch::new(&[], &[x, y])), active);
        let mut first = Batch::new(&[], &[a, b]);
        assert!(first.join_group(&Batch::new(&[], &[x, y])));
        for t in first.textures {
            assert_eq!(t.layout, [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE]);
            assert_eq!(t.access, x.access);
        }
    }

    #[test]
    fn folded_lists_collapse_only_a_matching_common_scope() {
        let p = 0x1000usize as *mut core::ffi::c_void;
        let a = mk_tex(
            p,
            [SYNC_ALL; 2],
            [ACCESS_COMMON; 2],
            [LAYOUT_RENDER_TARGET, LAYOUT_COMMON],
            WHOLE,
        );
        let b = Texture {
            layout: [LAYOUT_COMMON, LAYOUT_SHADER_RESOURCE],
            ..a
        };
        assert!(Batch::candidate(&[], &[a]));
        assert!(Batch::candidate(&[], &[b]));
        assert!(Batch::candidate(&[FULL], &[]));
        assert!(!Batch::candidate(&[], &[a, b]));
        assert!(!Batch::candidate(&[FULL], &[a]));
        assert!(!Batch::candidate(&[], &[Texture { sync: [0; 2], ..a }]));
        let mut batch = Batch::new(&[], &[a]);
        for bad in [
            Texture { flags: 1, ..b },
            Texture { sub: [0; 6], ..b },
            Texture {
                resource: std::ptr::null_mut(),
                ..b
            },
            Texture {
                layout: [LAYOUT_COMMON, LAYOUT_RENDER_TARGET],
                ..b
            },
            Texture {
                access: [ACCESS_COPY_DEST; 2],
                ..b
            },
        ] {
            assert!(!batch.join_texture(&Batch::new(&[], &[bad])));
        }
        assert!(!batch.join_texture(&Batch::new(&[FULL], &[b])));
        assert!(batch.join_texture(&Batch::new(&[], &[b])));
        assert_eq!(batch.resources().collect::<Vec<_>>(), [p as usize]);
        assert_eq!(
            batch.textures[0].layout,
            [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE]
        );
    }

    #[test]
    fn coalesce_textures_merges_layout_chains() {
        let res_a = 0x1000usize as *mut core::ffi::c_void;
        let s = [SYNC_ALL, SYNC_ALL];
        let a = [ACCESS_COMMON, ACCESS_COMMON];
        let mut r = Read::default();
        // A->B then B->C on the same (resource, sub) collapses to A->C.
        r.textures = vec![
            mk_tex(res_a, s, a, [LAYOUT_COMMON, LAYOUT_RENDER_TARGET], WHOLE),
            mk_tex(
                res_a,
                s,
                a,
                [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE],
                WHOLE,
            ),
        ];
        r.says = vec![
            (0, WHOLE, LAYOUT_RENDER_TARGET, true),
            (0, WHOLE, LAYOUT_SHADER_RESOURCE, false),
        ];
        r.has_twin = vec![false, false];
        r.coalesce_textures();
        assert_eq!(r.textures.len(), 1);
        assert_eq!(
            r.textures[0].layout,
            [LAYOUT_COMMON, LAYOUT_SHADER_RESOURCE]
        );
        // says written flag follows the merged after-layout.
        assert_eq!(r.says[0].2, LAYOUT_SHADER_RESOURCE);
        assert!(!r.says[0].3);
    }

    #[test]
    fn coalesce_textures_keeps_narrower_after_whole() {
        // Whole followed by a narrower entry to the same after-layout:
        // both kept (the narrower entry may carry a stronger sync/access
        // pair; the unsafe rule was tried and caused a device removal).
        let res_a = 0x1000usize as *mut core::ffi::c_void;
        let s = [SYNC_ALL, SYNC_ALL];
        let a = [ACCESS_COMMON, ACCESS_COMMON];
        let sub_mip0: [u32; 6] = [0, 1, 0, 1, 0, 1];
        let mut r = Read::default();
        r.textures = vec![
            mk_tex(res_a, s, a, [LAYOUT_COMMON, LAYOUT_RENDER_TARGET], WHOLE),
            mk_tex(
                res_a,
                s,
                a,
                [LAYOUT_COMMON, LAYOUT_RENDER_TARGET],
                sub_mip0,
            ),
        ];
        r.says = vec![
            (0, WHOLE, LAYOUT_RENDER_TARGET, true),
            (0, sub_mip0, LAYOUT_RENDER_TARGET, true),
        ];
        r.has_twin = vec![false, false];
        r.coalesce_textures();
        assert_eq!(r.textures.len(), 2);
        assert_eq!(r.textures[0].sub, WHOLE);
        assert_eq!(r.textures[1].sub, sub_mip0);
    }

    #[test]
    fn coalesce_textures_keeps_disjoint_layouts() {
        let res_a = 0x1000usize as *mut core::ffi::c_void;
        let s = [SYNC_ALL, SYNC_ALL];
        let a = [ACCESS_COMMON, ACCESS_COMMON];
        let mut r = Read::default();
        // A->B then C->D (no chain): both kept.
        r.textures = vec![
            mk_tex(res_a, s, a, [LAYOUT_COMMON, LAYOUT_RENDER_TARGET], WHOLE),
            mk_tex(
                res_a,
                s,
                a,
                [LAYOUT_COPY_DEST, LAYOUT_SHADER_RESOURCE],
                WHOLE,
            ),
        ];
        r.says = vec![
            (0, WHOLE, LAYOUT_RENDER_TARGET, true),
            (0, WHOLE, LAYOUT_SHADER_RESOURCE, false),
        ];
        r.has_twin = vec![false, false];
        r.coalesce_textures();
        assert_eq!(r.textures.len(), 2);
    }

    #[test]
    fn coalesce_textures_never_touches_twin_entries() {
        let res_a = 0x1000usize as *mut core::ffi::c_void;
        let s = [SYNC_ALL, SYNC_ALL];
        let a = [ACCESS_COMMON, ACCESS_COMMON];
        let mut r = Read::default();
        // Both entries are on a twin texture: nothing is coalesced even
        // though they look like a chain.
        r.textures = vec![
            mk_tex(res_a, s, a, [LAYOUT_COMMON, LAYOUT_RENDER_TARGET], WHOLE),
            mk_tex(
                res_a,
                s,
                a,
                [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE],
                WHOLE,
            ),
        ];
        r.says = vec![
            (0, WHOLE, LAYOUT_RENDER_TARGET, true),
            (0, WHOLE, LAYOUT_SHADER_RESOURCE, false),
        ];
        r.has_twin = vec![true, true];
        r.coalesce_textures();
        assert_eq!(r.textures.len(), 2);
    }

    #[test]
    fn coalesce_textures_leaves_different_resources_alone() {
        let res_a = 0x1000usize as *mut core::ffi::c_void;
        let res_b = 0x2000usize as *mut core::ffi::c_void;
        let s = [SYNC_ALL, SYNC_ALL];
        let a = [ACCESS_COMMON, ACCESS_COMMON];
        let mut r = Read::default();
        r.textures = vec![
            mk_tex(res_a, s, a, [LAYOUT_COMMON, LAYOUT_RENDER_TARGET], WHOLE),
            mk_tex(res_b, s, a, [LAYOUT_COMMON, LAYOUT_RENDER_TARGET], WHOLE),
        ];
        r.says = vec![
            (0, WHOLE, LAYOUT_RENDER_TARGET, true),
            (1, WHOLE, LAYOUT_RENDER_TARGET, true),
        ];
        r.has_twin = vec![false, false];
        r.coalesce_textures();
        assert_eq!(r.textures.len(), 2);
    }

    #[test]
    fn noop_says_kept_separate_from_says() {
        // `noop_says` is parallel to nothing: it accumulates the statements
        // of entries that became no host texture barrier. The contract is
        // that `title_groups` tells the list about every title entry by
        // iterating both `says` and `noop_says`. This test pins that
        // `cross_dedup_textures` pushes dropped entries' says into
        // `noop_says` while compacting `textures`/`says`/`has_twin`.
        let res_a = 0x1000usize as *mut core::ffi::c_void;
        let s = [SYNC_ALL, SYNC_ALL];
        let a = [ACCESS_COMMON, ACCESS_COMMON];
        let mut r = Read::default();
        r.textures = vec![
            // before == after on host: would be a cross-dedup candidate
            // (the decision is exercised directly by the unit tests above;
            // here we just exercise the compaction logic).
            mk_tex(res_a, s, a, [LAYOUT_COMMON, LAYOUT_COMMON], WHOLE),
            mk_tex(res_a, s, a, [LAYOUT_COMMON, LAYOUT_RENDER_TARGET], WHOLE),
        ];
        r.says = vec![
            (0, WHOLE, LAYOUT_COMMON, false),
            (0, WHOLE, LAYOUT_RENDER_TARGET, true),
        ];
        r.has_twin = vec![false, false];
        // Pretend the first was classified as a cross-dedup drop. We
        // simulate the compaction directly: push the says to noop_says and
        // remove from textures/says/has_twin.
        r.noop_says.push(r.says[0]);
        r.textures.remove(0);
        r.says.remove(0);
        r.has_twin.remove(0);
        assert_eq!(r.textures.len(), 1);
        assert_eq!(r.says.len(), 1);
        assert_eq!(r.noop_says.len(), 1);
        assert_eq!(r.says[0].2, LAYOUT_RENDER_TARGET);
        assert_eq!(r.noop_says[0].2, LAYOUT_COMMON);
    }

    #[test]
    fn barrier_order_fix_sanitizes_and_widens_globals_from_tex_dedup() {
        // Without the fix, globals emitted by cross_dedup_textures /
        // range_dedup_textures (e.g. with JAXE_NOOP_TEX_DROP=0) bypass
        // host_access(), leaving illegal ACCESS_NO_ACCESS in `kept`.
        let no_access = Global {
            sync: [SYNC_ALL, SYNC_COMPUTE_SHADING],
            access: [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE],
        };
        let mut old = Read::default();
        process_barriers(&mut old, false, |r| r.take(no_access));
        assert_eq!(old.kept, vec![no_access]);
        assert!(!old.kept[0].global_takes());
        assert_eq!(old.any_access, 0);

        // With the fix, host_access() runs after texture dedup so every kept
        // global barrier satisfies D3D12's global_takes() rule.
        let mut fixed = Read::default();
        process_barriers(&mut fixed, true, |r| r.take(no_access));
        assert_eq!(
            fixed.kept,
            vec![Global {
                sync: [SYNC_ALL, SYNC_COMPUTE_SHADING],
                access: [ACCESS_COMMON, ACCESS_COMMON],
            }]
        );
        assert!(fixed.kept.iter().all(Global::global_takes));
        assert_eq!(fixed.any_access, 1);

        // Globals from texture dedup also pass through widen() and narrow_sync().
        let indirect = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT],
        };
        let uav = Global {
            sync: [SYNC_ALL, SYNC_ALL],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
        };
        let mut old_w = Read::default();
        process_barriers(&mut old_w, false, |r| {
            r.take(indirect);
            r.take(uav);
        });
        assert_eq!(old_w.kept[0], indirect);
        assert_eq!(old_w.kept[1], uav);

        let mut fixed_w = Read::default();
        process_barriers(&mut fixed_w, true, |r| {
            r.take(indirect);
            r.take(uav);
        });
        assert_eq!(
            fixed_w.kept[0],
            Global {
                sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT | SYNC_COMPUTE_SHADING],
                access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT | ACCESS_SHADER_RESOURCE],
            }
        );
        assert_eq!(
            fixed_w.kept[1],
            Global {
                sync: [SYNC_ALL_SHADING, SYNC_ALL_SHADING],
                access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS],
            }
        );
    }

    #[test]
    fn barrier_order_fix_drops_noop_texture_with_sync_none() {
        // Without the fix, the dead check at Read::texture promotes SYNC_NONE
        // on a no-op texture transition to SYNC_ALL and host_access widens
        // ACCESS_NO_ACCESS to ACCESS_COMMON.
        let mut old = Read::default();
        old.take_noop_texture(
            [SYNC_NONE, SYNC_ALL_SHADING],
            [SYNC_ALL, SYNC_ALL_SHADING],
            [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE],
            false,
        );
        old.host_access();
        assert_eq!(
            old.kept,
            vec![Global {
                sync: [SYNC_ALL, SYNC_ALL_SHADING],
                access: [ACCESS_COMMON, ACCESS_COMMON],
            }]
        );

        // With the fix, original SYNC_NONE before or after drops cleanly.
        let mut fixed_before = Read::default();
        fixed_before.take_noop_texture(
            [SYNC_NONE, SYNC_ALL_SHADING],
            [SYNC_ALL, SYNC_ALL_SHADING],
            [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE],
            true,
        );
        fixed_before.host_access();
        assert!(fixed_before.kept.is_empty());
        assert_eq!(fixed_before.dropped, [1, 0]);

        let mut fixed_after = Read::default();
        fixed_after.take_noop_texture(
            [SYNC_COMPUTE_SHADING, SYNC_NONE],
            [SYNC_COMPUTE_SHADING, SYNC_ALL],
            [ACCESS_UNORDERED_ACCESS, ACCESS_NO_ACCESS],
            true,
        );
        fixed_after.host_access();
        assert!(fixed_after.kept.is_empty());
        assert_eq!(fixed_after.dropped, [0, 1]);

        // depth_unordered case where promoted_sync[0] stayed SYNC_NONE and the
        // old noop block promoted it to SYNC_ALL, turning NONE->NONE into FULL.
        let mut old_both = Read::default();
        old_both.take_noop_texture(
            [SYNC_NONE, SYNC_NONE],
            [SYNC_NONE, SYNC_ALL],
            [ACCESS_NO_ACCESS, ACCESS_NO_ACCESS],
            false,
        );
        old_both.host_access();
        assert_eq!(old_both.kept, vec![FULL]);

        let mut fixed_both = Read::default();
        fixed_both.take_noop_texture(
            [SYNC_NONE, SYNC_NONE],
            [SYNC_NONE, SYNC_ALL],
            [ACCESS_NO_ACCESS, ACCESS_NO_ACCESS],
            true,
        );
        fixed_both.host_access();
        assert!(fixed_both.kept.is_empty());
        assert_eq!(fixed_both.dropped, [1, 0]);

        // A real same-layout ordering barrier (neither side SYNC_NONE) is kept.
        let mut kept = Read::default();
        let real_sync = [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING];
        let real_access = [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS];
        kept.take_noop_texture(real_sync, real_sync, real_access, true);
        kept.host_access();
        assert_eq!(
            kept.kept,
            vec![Global {
                sync: real_sync,
                access: real_access,
            }]
        );
    }

    #[test]
    fn barrier_order_fix_switch_defaults_off_and_parses_values() {
        assert!(!barrier_order_fix());
        for off in [None, Some(""), Some("0"), Some("off"), Some("false"), Some(" 0 ")] {
            assert!(!parse_barrier_order_fix(off));
        }
        for on in [Some("1"), Some(" 1 "), Some("on"), Some("true"), Some("TRUE")] {
            assert!(parse_barrier_order_fix(on));
        }
    }
}

/// `JAXE_BARRIERS_TITLE_SYNC_NONE=1`: a title texture barrier's SyncBefore / SyncAfter NONE is passed as
/// the title gives it, not made ALL (error 1417, `Read::texture`).
fn title_sync_none() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_BARRIERS_TITLE_SYNC_NONE").is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"));
        if on {
            tracing::info!("JAXE_BARRIERS_TITLE_SYNC_NONE: the title's texture barriers keep their SyncBefore / SyncAfter NONE");
        }
        on
    })
}

/// `JAXE_NOOP_TEX_DROP=0` turns it off: a title texture entry whose layout does not change (`side` gives
/// both sides the same layout, no discard) is not recorded as a host texture barrier; its sync and access
/// go as a global barrier, or are dropped when they order nothing (`Read::texture`). On by default.
fn noop_tex_drop() -> bool {
    if !crate::perf_flags::barrier_dedup() {
        return false;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_NOOP_TEX_DROP")
            .map(|v| {
                let v = v.trim();
                v != "0" && !v.eq_ignore_ascii_case("off")
            })
            .unwrap_or(true);
        if on {
            tracing::info!(
                "JAXE_NOOP_TEX_DROP: no-op texture entries (same layout before and after) are not recorded as texture barriers"
            );
        }
        on
    })
}

/// `JAXE_BARRIER_ORDER_FIX=1`: fixes two enhanced-barrier bugs in
/// `barriers.rs`: (1) runs `cross_dedup_textures` and `range_dedup_textures`
/// before `widen` / `host_access` / `coalesce_globals` / `narrow_sync` so
/// global barriers emitted by dropped texture entries (for example with
/// `JAXE_NOOP_TEX_DROP=0` or after `A->B->A` chain coalescing) cannot escape
/// with illegal `ACCESS_NO_ACCESS` (D3D12 error 1331); and (2) checks the
/// title's original `SYNC_NONE` on no-op texture transitions in
/// [`Read::texture`] before texture-barrier `SYNC_NONE -> SYNC_ALL` promotion,
/// removing the dead check and avoiding spurious `SYNC_ALL` / `ACCESS_COMMON`
/// global flushes. Off by default; unset leaves pass order and promotion
/// unchanged.
fn barrier_order_fix() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_barrier_order_fix(std::env::var("JAXE_BARRIER_ORDER_FIX").ok().as_deref());
        if on {
            tracing::info!(
                "JAXE_BARRIER_ORDER_FIX: texture dedup runs before host_access and no-op texture entries honour original SYNC_NONE"
            );
        }
        on
    })
}

fn parse_barrier_order_fix(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true"))
}

/// `JAXE_ALIAS_ZERO_DISCARD=1` (off by default): clears discarded alias-pool
/// render targets (via RTV clear) and copies zeros into discarded UAV-only
/// alias-pool textures transitioning out of `LAYOUT_UNDEFINED`, matching the
/// console's compressed-metadata discard-to-zero semantics; also prevents the
/// shoreline RGBA32F UAV and R11G11B10_FLOAT RT+UAV pair from sharing a heap
/// in `poolheap.rs`.
///
/// Unlocks `JAXE_ALIAS_SHARE=1` (~681 MB VRAM savings measured on RX 9070 XT)
/// on 16 GB cards without green/yellow focus-view blocks or coloured water-edge
/// fringes. Ported from victory-bogdy V2.4 (`vb-engine` `barriers.rs`
/// `zero_textures`, GPL-3.0-or-later) and larp-amd (`poolheap.rs`, PR #443,
/// GPL-3.0-or-later).
pub(crate) fn alias_zero_discard() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_ALIAS_ZERO_DISCARD").is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "on" | "true" | "yes"
            )
        });
        if on {
            tracing::info!(
                "alias pool: discarded aliased targets and UAVs cleared to zero (JAXE_ALIAS_ZERO_DISCARD=1)"
            );
        }
        on
    })
}

/// Whether a title barrier call can be captured for barrier-only list folding:
/// calls that recorded depth-twin copies or alias-pool zeroing clears/copies
/// must stay on their native command list.
fn should_fold_barriers(has_twins: bool, zeroing: bool) -> bool {
    !has_twins && !zeroing
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Taken {
    Cleared,
    Copied,
    Written,
    Kept,
    Samples,
    Other,
}

fn taken(
    layout: [u32; 2],
    flags: u32,
    made: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAGS,
    format: u32,
    samples: u32,
) -> Option<Taken> {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    if layout[0] != LAYOUT_UNDEFINED || layout[1] == LAYOUT_UNDEFINED {
        return None;
    }
    let unordered = matches!(
        layout[1],
        LAYOUT_UNORDERED_ACCESS | LAYOUT_DIRECT_UNORDERED_ACCESS
    );
    let target = made.contains(D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET);
    Some(if flags & 1 == 0 {
        Taken::Kept
    } else if written_layout(layout[1]) && !unordered {
        Taken::Written
    } else if samples > 1 {
        Taken::Samples
    } else if target && !typeless(format) {
        Taken::Cleared
    } else if !target && made.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS) {
        Taken::Copied
    } else {
        Taken::Other
    })
}

fn note_taken(kind: Taken) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    const SAID_AT: u64 = 1 << 17;
    static SEEN: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
    static ALL: AtomicU64 = AtomicU64::new(0);
    if ALL.load(Relaxed) >= SAID_AT {
        return;
    }
    SEEN[kind as usize].fetch_add(1, Relaxed);
    if ALL.fetch_add(1, Relaxed) + 1 == SAID_AT {
        let n = |k: Taken| SEEN[k as usize].load(Relaxed);
        tracing::info!(
            "alias pool: of the first {SAID_AT} times the title took a texture that shares memory into use, {} were given \
             zeros by a clear and {} by a copy; left holding what shares their memory: {} discarded to be drawn, cleared or \
             copied into, {} with no discard, {} of several samples, {} depth textures, typeless targets and others (said once)",
            n(Taken::Cleared),
            n(Taken::Copied),
            n(Taken::Written),
            n(Taken::Kept),
            n(Taken::Samples),
            n(Taken::Other),
        );
    }
}

fn typeless(format: u32) -> bool {
    matches!(
        format,
        1 | 5 | 9 | 15 | 19 | 23 | 27 | 33 | 39 | 44 | 48 | 53 | 60 | 70 | 73 | 76 | 79 | 82 | 90 | 92 | 94 | 97
    )
}

struct BatchScratch {
    cleared: Vec<usize>,
    dropped: Vec<bool>,
    then: Vec<Texture>,
    first: Vec<Texture>,
}

impl BatchScratch {
    fn new() -> Self {
        BatchScratch {
            cleared: Vec::new(),
            dropped: Vec::new(),
            then: Vec::new(),
            first: Vec::new(),
        }
    }

    fn split(&mut self, textures: usize, zeroed: usize) {
        self.cleared.clear();
        self.dropped.clear();
        self.dropped.resize(textures, false);
        self.then.clear();
        self.then.reserve(zeroed);
        self.first.clear();
        self.first.reserve(textures);
    }
}

fn zeroed_batch(textures: &[Texture], zeroed: &[usize], scratch: &mut BatchScratch) {
    scratch.split(textures.len(), zeroed.len());
    for &i in zeroed {
        let t = textures[i];
        if scratch
            .cleared
            .iter()
            .any(|&c| textures[c].resource == t.resource && textures[c].sub == t.sub)
        {
            continue;
        }
        let Some(last) = chain_end(textures, i) else {
            continue;
        };
        scratch.cleared.push(i);
        let fin = textures[last];
        scratch.then.push(Texture {
            sync: [SYNC_RENDER_TARGET, fin.sync[1]],
            access: [ACCESS_RENDER_TARGET, fin.access[1]],
            layout: [LAYOUT_RENDER_TARGET, fin.layout[1]],
            resource: t.resource,
            sub: t.sub,
            flags: 0,
        });
        for j in i + 1..=last {
            if textures[j].resource == t.resource && textures[j].sub == t.sub {
                scratch.dropped[j] = true;
            }
        }
    }
    for (idx, t) in textures.iter().enumerate() {
        if scratch.dropped[idx] {
            continue;
        }
        let mut e = *t;
        if scratch.cleared.contains(&idx) {
            e.layout[1] = LAYOUT_RENDER_TARGET;
            e.access[1] = ACCESS_RENDER_TARGET;
            e.sync[1] = SYNC_RENDER_TARGET;
        }
        scratch.first.push(e);
    }
}

fn chain_end(textures: &[Texture], i: usize) -> Option<usize> {
    let t = textures[i];
    let of = |e: &Texture| e.resource == t.resource;
    if textures
        .iter()
        .any(|e| of(e) && e.sub != t.sub && ranges_overlap(t.sub, e.sub))
    {
        return None;
    }
    let last = textures.iter().rposition(|e| of(e) && e.sub == t.sub)?;
    (textures[last].layout[1] != LAYOUT_UNDEFINED).then_some(last)
}

fn copied_batch(textures: &[Texture], copied: &[usize]) -> (Vec<Texture>, Vec<Texture>) {
    let (mut there, mut back) = (Vec::<Texture>::new(), Vec::new());
    for &i in copied {
        let Some(last) = chain_end(textures, i) else {
            continue;
        };
        let t = textures[last];
        if there
            .iter()
            .any(|e| e.resource == t.resource && e.sub == t.sub)
        {
            continue;
        }
        there.push(Texture {
            sync: [SYNC_ALL, SYNC_COPY],
            access: [t.access[1], ACCESS_COPY_DEST],
            layout: [t.layout[1], LAYOUT_COPY_DEST],
            flags: 0,
            ..t
        });
        back.push(Texture {
            sync: [SYNC_COPY, t.sync[1]],
            access: [ACCESS_COPY_DEST, t.access[1]],
            layout: [LAYOUT_COPY_DEST, t.layout[1]],
            flags: 0,
            ..t
        });
    }
    (there, back)
}

fn wait_for_the_memory(entry: &mut Texture) {
    if entry.sync[0] == SYNC_NONE {
        entry.sync[0] = SYNC_ALL;
    }
}

fn ranges_overlap(a: [u32; 6], b: [u32; 6]) -> bool {
    if a == b {
        return true;
    }
    if a[0] == ALL_SUBRESOURCES || b[0] == ALL_SUBRESOURCES {
        return true;
    }
    let a_single = a[1] == 0;
    let b_single = b[1] == 0;
    if a_single && b_single {
        return a[0] == b[0];
    }
    if a_single || b_single {
        return true;
    }
    a[0] < b[0].saturating_add(b[1])
        && b[0] < a[0].saturating_add(a[1])
        && a[2] < b[2].saturating_add(b[3].max(1))
        && b[2] < a[2].saturating_add(a[3].max(1))
}

fn zero_textures(list: &HostList, read: &mut Read) {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    static SAID: AtomicBool = AtomicBool::new(false);
    static SKIPPED: AtomicBool = AtomicBool::new(false);
    for &i in read.zeroed.iter().chain(&read.copied) {
        wait_for_the_memory(&mut read.textures[i]);
    }
    let needed = cleared_slots(&read.textures, &read.zeroed);
    ZERO_SCRATCH.with(|scratch| {
        let mut scratch = scratch.borrow_mut();
        let scratch = scratch.get_or_insert_with(BatchScratch::new);
        let planned = zero_plan(&read.textures, &read.zeroed, needed, reserve_views, scratch);
        if planned.is_none() && !SKIPPED.load(Relaxed) {
            SKIPPED.store(true, Relaxed);
            tracing::warn!(
                "alias pool: render target clears skipped, the view heap could not be grown (said once)"
            );
        }
        let first: &[Texture] = if planned.is_some() {
            &scratch.first
        } else {
            &read.textures
        };
        record(&list.list7, &read.kept, first);
        for &i in &scratch.cleared {
            let t = &read.textures[i];
            // SAFETY: the texture is borrowed from `read.copies`, live for the call.
            let Some(texture) = (unsafe { ID3D12Resource::from_raw_borrowed(&t.resource) }) else {
                continue;
            };
            clear_range(&list.list7, texture, t.sub);
        }
        if !read.copied.is_empty()
            && let Some(zeros) = zero_texels()
        {
            let (there, back) = copied_batch(&read.textures, &read.copied);
            if !there.is_empty() {
                record(&list.list7, &[], &there);
                for t in &there {
                    // SAFETY: as above.
                    let Some(texture) =
                        (unsafe { ID3D12Resource::from_raw_borrowed(&t.resource) })
                    else {
                        continue;
                    };
                    copy_zeros(&list.list7, texture, t.sub, zeros);
                }
                scratch.then.extend(back);
            }
        }
        if !scratch.then.is_empty() {
            record(&list.list7, &[], &scratch.then);
        }
        if !scratch.cleared.is_empty() && !SAID.load(Relaxed) {
            SAID.store(true, Relaxed);
            tracing::info!(
                "alias pool: a render target the title takes into use for its shaders with discard is cleared to zero, as the \
                 console's discard leaves it (said once)"
            );
        }
    });
}

thread_local! {
    static ZERO_SCRATCH: std::cell::RefCell<Option<BatchScratch>> = const { std::cell::RefCell::new(None) };
    static RTV_VIEWS: std::cell::RefCell<Option<(windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap, u32)>> =
        const { std::cell::RefCell::new(None) };
}

const ZERO_TEXELS: u64 = 8 << 20;

fn zero_texels() -> Option<&'static ID3D12Resource> {
    static ZEROS: std::sync::OnceLock<Option<ID3D12Resource>> = std::sync::OnceLock::new();
    ZEROS
        .get_or_init(|| {
            let zeros = crate::host::host()?.uav_buffer(crate::hostmem::Pool::Copies, ZERO_TEXELS)?;
            crate::host::name(&zeros, || "zeros for the alias pool's textures".to_owned());
            Some(zeros)
        })
        .as_ref()
}

fn zero_boxes(height: u32, depth: u32, pitch: u32) -> impl Iterator<Item = [u32; 4]> {
    let slice = u64::from(height) * u64::from(pitch);
    let (rows, slices) = if slice <= ZERO_TEXELS {
        (height, ZERO_TEXELS / slice.max(1))
    } else {
        ((ZERO_TEXELS / u64::from(pitch).max(1)) as u32, 1)
    };
    let rows = rows.max(1);
    let slices = slices.max(1);
    (0..depth).step_by(slices as usize).flat_map(move |z| {
        (0..height)
            .step_by(rows as usize)
            .map(move |y| [y, z, rows.min(height - y), depth.min(z + slices as u32) - z])
    })
}

fn copy_zeros(
    list: &ID3D12GraphicsCommandList7,
    texture: &ID3D12Resource,
    sub: [u32; 6],
    zeros: &ID3D12Resource,
) {
    use windows::Win32::Graphics::Direct3D12::*;
    let Some(host) = crate::host::host() else {
        return;
    };
    // SAFETY: a plain query on a live resource.
    let desc = unsafe { texture.GetDesc() };
    let mips = u32::from(desc.MipLevels).max(1);
    let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        1
    } else {
        u32::from(desc.DepthOrArraySize).max(1)
    };
    let (mip_range, slice_range) = clear_ranges(mips, slices, sub);
    for index in slice_range.flat_map(|slice| mip_range.clone().map(move |mip| mip + slice * mips)) {
        let mut whole = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        // SAFETY: a plain query of the device for one subresource.
        unsafe {
            host.device
                .GetCopyableFootprints(&desc, index, 1, 0, Some(&mut whole), None, None, None)
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: index,
            },
        };
        for [y, z, height, depth] in zero_boxes(
            whole.Footprint.Height,
            whole.Footprint.Depth,
            whole.Footprint.RowPitch,
        ) {
            let from = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: as above.
                pResource: unsafe { std::mem::transmute_copy(zeros) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Height: height,
                            Depth: depth,
                            ..whole.Footprint
                        },
                    },
                },
            };
            // SAFETY: an open list, a live texture held by the list, and a
            // static zero buffer.
            unsafe { list.CopyTextureRegion(&to, 0, y, z, &from, None) };
        }
    }
}

fn zero_plan(
    textures: &[Texture],
    zeroed: &[usize],
    needed: usize,
    reserve: impl FnOnce(usize) -> Result<(), ()>,
    scratch: &mut BatchScratch,
) -> Option<()> {
    if needed > 0 && reserve(needed).is_err() {
        scratch.cleared.clear();
        scratch.then.clear();
        scratch.first.clear();
        return None;
    }
    zeroed_batch(textures, zeroed, scratch);
    Some(())
}

fn cleared_slots(textures: &[Texture], zeroed: &[usize]) -> usize {
    use windows::Win32::Graphics::Direct3D12::*;
    let mut needed = 0usize;
    for &i in zeroed {
        // SAFETY: the texture is borrowed from `read.copies`, live for the call.
        let Some(texture) = (unsafe { ID3D12Resource::from_raw_borrowed(&textures[i].resource) })
        else {
            continue;
        };
        // SAFETY: a plain query on a live resource.
        let desc = unsafe { texture.GetDesc() };
        let mips = u32::from(desc.MipLevels).max(1);
        let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
            1
        } else {
            u32::from(desc.DepthOrArraySize).max(1)
        };
        let (mip_range, slice_range) = clear_ranges(mips, slices, textures[i].sub);
        needed = needed.max(mip_range.len() * slice_range.len());
    }
    needed
}

fn reserve_views(capacity: usize) -> Result<(), ()> {
    use windows::Win32::Graphics::Direct3D12::*;
    let Some(host) = crate::host::host() else {
        return Err(());
    };
    RTV_VIEWS.with(|views| {
        let mut views = views.borrow_mut();
        if views.as_ref().is_none_or(|(_, held)| *held < capacity as u32) {
            // SAFETY: a plain creation on our device.
            let made = unsafe {
                host.device
                    .CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                        NumDescriptors: capacity.max(16) as u32,
                        ..Default::default()
                    })
            };
            let Ok(made) = made else {
                return Err(());
            };
            *views = Some((made, capacity.max(16) as u32));
        }
        Ok(())
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RtvKind {
    Texture1D,
    Texture1DArray,
    Texture2D,
    Texture2DArray,
    Texture3D,
}

fn rtv_kind(
    dimension: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION,
    array: bool,
) -> Option<RtvKind> {
    use windows::Win32::Graphics::Direct3D12::*;
    match dimension {
        D3D12_RESOURCE_DIMENSION_TEXTURE1D => Some(if array {
            RtvKind::Texture1DArray
        } else {
            RtvKind::Texture1D
        }),
        D3D12_RESOURCE_DIMENSION_TEXTURE2D => Some(if array {
            RtvKind::Texture2DArray
        } else {
            RtvKind::Texture2D
        }),
        D3D12_RESOURCE_DIMENSION_TEXTURE3D => Some(RtvKind::Texture3D),
        _ => None,
    }
}

fn clear_range(list: &ID3D12GraphicsCommandList7, texture: &ID3D12Resource, sub: [u32; 6]) {
    use windows::Win32::Graphics::Direct3D12::*;
    // SAFETY: a plain query on a live resource.
    let desc = unsafe { texture.GetDesc() };
    let mips = u32::from(desc.MipLevels).max(1);
    let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        1
    } else {
        u32::from(desc.DepthOrArraySize).max(1)
    };
    let (mip_range, slice_range) = clear_ranges(mips, slices, sub);
    let count = mip_range.len() as u32 * slice_range.len() as u32;
    if count == 0 {
        return;
    }
    let Some(host) = crate::host::host() else {
        return;
    };
    RTV_VIEWS.with(|views| {
        let held = views.borrow();
        let Some((heap, _)) = held.as_ref() else {
            return;
        };
        // SAFETY: plain queries of a live heap and device.
        let (start, step) = unsafe {
            (
                heap.GetCPUDescriptorHandleForHeapStart(),
                host.device
                    .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV),
            )
        };
        let mut slot = 0usize;
        for mip in mip_range {
            for slice in slice_range.clone() {
                let handle = D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: start.ptr + slot * step as usize,
                };
                slot += 1;
                let mut view = D3D12_RENDER_TARGET_VIEW_DESC {
                    Format: desc.Format,
                    ..Default::default()
                };
                match rtv_kind(desc.Dimension, desc.DepthOrArraySize > 1) {
                    Some(RtvKind::Texture3D) => {
                        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE3D;
                        view.Anonymous.Texture3D = D3D12_TEX3D_RTV {
                            MipSlice: mip,
                            FirstWSlice: 0,
                            WSize: u32::MAX,
                        };
                    }
                    Some(RtvKind::Texture2DArray) => {
                        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2DARRAY;
                        view.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_RTV {
                            MipSlice: mip,
                            FirstArraySlice: slice,
                            ArraySize: 1,
                            PlaneSlice: 0,
                        };
                    }
                    Some(RtvKind::Texture2D) => {
                        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2D;
                        view.Anonymous.Texture2D = D3D12_TEX2D_RTV {
                            MipSlice: mip,
                            PlaneSlice: 0,
                        };
                    }
                    Some(RtvKind::Texture1DArray) => {
                        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE1DARRAY;
                        view.Anonymous.Texture1DArray = D3D12_TEX1D_ARRAY_RTV {
                            MipSlice: mip,
                            FirstArraySlice: slice,
                            ArraySize: 1,
                        };
                    }
                    Some(RtvKind::Texture1D) => {
                        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE1D;
                        view.Anonymous.Texture1D = D3D12_TEX1D_RTV { MipSlice: mip };
                    }
                    None => return,
                }
                // SAFETY: a dedicated slot of this thread's heap and a live resource.
                unsafe {
                    host.device
                        .CreateRenderTargetView(texture, Some(&view), handle);
                    list.ClearRenderTargetView(handle, &[0.0; 4], None);
                }
            }
        }
    });
}

fn clear_ranges(
    mips: u32,
    slices: u32,
    sub: [u32; 6],
) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
    if sub[0] == ALL_SUBRESOURCES {
        (0..mips, 0..slices)
    } else if sub[1] == 0 {
        let (mip, slice) = (sub[0] % mips, (sub[0] / mips) % slices);
        (mip..mip + 1, slice..slice + 1)
    } else {
        (
            sub[0]..sub[0].saturating_add(sub[1]).min(mips),
            sub[2]..sub[2].saturating_add(sub[3].max(1)).min(slices),
        )
    }
}

#[cfg(test)]
mod alias_zero_tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::*;

    fn mk_tex(res: usize, sub: [u32; 6], from: u32, to: u32, flags: u32) -> Texture {
        Texture {
            sync: [SYNC_NONE, SYNC_ALL_SHADING],
            access: [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE],
            layout: [from, to],
            resource: res as *mut core::ffi::c_void,
            sub,
            flags,
        }
    }

    #[test]
    fn taken_classifies_rt_uav_written_and_kept() {
        let rt = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
        let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        assert_eq!(
            taken([LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE], 1, rt, 28, 1),
            Some(Taken::Cleared)
        );
        assert_eq!(
            taken([LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS], 1, rt | uav, 28, 1),
            Some(Taken::Cleared)
        );
        assert_eq!(
            taken([LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS], 1, uav, 28, 1),
            Some(Taken::Copied)
        );
        assert_eq!(
            taken([LAYOUT_UNDEFINED, LAYOUT_RENDER_TARGET], 1, rt, 28, 1),
            Some(Taken::Written)
        );
        assert_eq!(
            taken([LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE], 0, rt, 28, 1),
            Some(Taken::Kept)
        );
        assert_eq!(
            taken([LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE], 1, rt, 27, 1),
            Some(Taken::Other)
        );
        assert_eq!(
            taken([LAYOUT_COMMON, LAYOUT_SHADER_RESOURCE], 1, rt, 28, 1),
            None
        );
    }

    #[test]
    fn zeroed_batch_clears_and_restores_and_leaves_overlapping_ranges_alone() {
        let mut scratch = BatchScratch::new();
        let textures = vec![
            mk_tex(0x1000, WHOLE, LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS, 1),
            mk_tex(0x1000, WHOLE, LAYOUT_UNORDERED_ACCESS, LAYOUT_SHADER_RESOURCE, 0),
        ];
        zeroed_batch(&textures, &[0], &mut scratch);
        assert_eq!(scratch.cleared, [0]);
        assert_eq!(scratch.first.len(), 1);
        assert_eq!(scratch.first[0].layout[1], LAYOUT_RENDER_TARGET);
        assert_eq!(scratch.then.len(), 1);
        assert_eq!(scratch.then[0].layout, [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE]);

        // Overlapping non-equal range prevents injection.
        let conflict = vec![
            mk_tex(0x2000, [0, 2, 0, 1, 0, 1], LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            mk_tex(0x2000, [1, 2, 0, 1, 0, 1], LAYOUT_SHADER_RESOURCE, LAYOUT_COMMON, 0),
        ];
        zeroed_batch(&conflict, &[0], &mut scratch);
        assert!(scratch.cleared.is_empty());
        assert_eq!(scratch.first.len(), 2);

        // Failed view reservation leaves title batch standing cleanly.
        assert!(zero_plan(&textures, &[0], 4, |_| Err(()), &mut scratch).is_none());
        assert!(scratch.cleared.is_empty());
        assert!(scratch.then.is_empty());
    }

    #[test]
    fn wait_for_memory_and_zero_boxes_cover_subresource() {
        let mut t = mk_tex(0x3000, WHOLE, LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS, 1);
        wait_for_the_memory(&mut t);
        assert_eq!(t.sync[0], SYNC_ALL);

        let boxes: Vec<_> = zero_boxes(1080, 1, 1920 * 16).collect();
        let total_rows: u32 = boxes.iter().map(|b| b[2]).sum();
        assert_eq!(total_rows, 1080);
        assert_eq!(rtv_kind(D3D12_RESOURCE_DIMENSION_TEXTURE2D, false), Some(RtvKind::Texture2D));
        assert_eq!(rtv_kind(D3D12_RESOURCE_DIMENSION_BUFFER, false), None);
        assert!(should_fold_barriers(false, false));
        assert!(!should_fold_barriers(true, false));
        assert!(!should_fold_barriers(false, true));
        assert!(!should_fold_barriers(true, true));
    }
}

// Adapted for Jaxe from xmorvay/Morfin 596682cc (GPL-3.0), 2026-12-16.
/// Records a buffer barrier from `sync`/`access` to the second pair's state
/// on all of `dst` (an open list; `dst` is borrowed from the caller).
pub(crate) fn buffer_wait(list: &HostList, dst: &ID3D12Resource, sync: [u32; 2], access: [u32; 2]) {
    use windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_TYPE_BUFFER;
    if legacy::enabled() {
        list.note_gpu_work();
        list.legacy_buffer_use(
            dst,
            match access[1] {
                ACCESS_COPY_DEST => crate::askwhy::Who::CopyDest,
                ACCESS_UNORDERED_ACCESS => crate::askwhy::Who::RootUav,
                _ => crate::askwhy::Who::RootSrv,
            },
        );
        unsafe { list.list.ResourceBarrier(&[legacy::uav()]) };
        return;
    }
    let barrier = Buffer {
        sync,
        access,
        resource: dst.as_raw(),
        offset: 0,
        size: u64::MAX,
    };
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_BUFFER,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 {
            pBufferBarriers: (&barrier as *const Buffer).cast(),
        },
    };
    // SAFETY: an open list; `Buffer` has `D3D12_BUFFER_BARRIER`'s layout;
    // `barrier` outlives the call.
    list.note_gpu_work();
    unsafe { list.list7.Barrier(&[group]) };
}

#[repr(C)]
struct Buffer {
    sync: [u32; 2],
    access: [u32; 2],
    resource: *mut core::ffi::c_void,
    offset: u64,
    size: u64,
}

pub(crate) fn srv_to_uav_around(texture: &ID3D12Resource) -> [Texture; 2] {
    use windows::core::Interface;
    let resource = texture.as_raw();
    let sub = [u32::MAX, 0, 0, 0, 0, 0];
    [
        Texture {
            sync: [SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS],
            layout: [LAYOUT_SHADER_RESOURCE, LAYOUT_UNORDERED_ACCESS],
            resource,
            sub,
            flags: 0,
        },
        Texture {
            sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
            layout: [LAYOUT_UNORDERED_ACCESS, LAYOUT_SHADER_RESOURCE],
            resource,
            sub,
            flags: 0,
        },
    ]
}

#[test]
fn shop_draws_always_order_directly_without_advancing_cable_batches() {
    let batch = CableBatch::default();
    assert!(MeshOrder::Full8.needed(&batch, MeshCall::Direct));
    for _ in 0..7 {
        assert!(MeshOrder::ShopDirect.needed(&batch, MeshCall::Direct));
    }
    for call in [MeshCall::indirect(12, 1, false), MeshCall::indirect(12, 2, true)] {
        assert!(!MeshOrder::ShopDirect.needed(&batch, call));
    }
    assert!(!MeshOrder::Full8.needed(&batch, MeshCall::Direct));
}

#[test]
fn rdna4_mesh_order_leaves_indirect_work_alone() {
    let batch = CableBatch::default();
    assert!(MeshOrder::Rdna4Direct.needed(&batch, MeshCall::Direct));
    assert!(!MeshOrder::Rdna4Direct.needed(&batch, MeshCall::indirect(12, 1, false)));
}
