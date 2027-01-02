//! D3D12 state translation adapted from cgz12345/vodka-legacy
//! 4ea86be0286022ec0e94050defc0d7f1314b88f1, larp-gpu/barriers/legacy.rs (GPL-3.0-or-later).
//! Enabled once, only by the selected gameplay device. Probes must never enable it.
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::{Global, LAYOUT_UNDEFINED, Texture};
use crate::askwhy::Who;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SUPPORTS_WAVE32: AtomicBool = AtomicBool::new(false);

static POINT_MIP: AtomicBool = AtomicBool::new(false);
static CONSERVATIVE: AtomicBool = AtomicBool::new(false);

// Both barrier models can use the unpack vertex path.
pub(crate) fn probe_raster(device: &ID3D12Device) {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: the query writes the matching options structure.
    unsafe {
        if device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS,
                (&raw mut options).cast(),
                size_of_val(&options) as u32,
            )
            .is_ok()
        {
            CONSERVATIVE.store(
                options.ConservativeRasterizationTier
                    != D3D12_CONSERVATIVE_RASTERIZATION_TIER_NOT_SUPPORTED,
                Relaxed,
            );
        }
    }
}

pub(crate) fn enable(device: &ID3D12Device) {
    let mut waves = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
    probe_raster(device);
    let mut filters = D3D12_FEATURE_DATA_D3D12_OPTIONS19::default();
    // SAFETY: each query writes a matching structure of its exact size.
    unsafe {
        let queried = device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS1,
                (&raw mut waves).cast(),
                size_of_val(&waves) as u32,
            )
            .is_ok();
        SUPPORTS_WAVE32.store(
            queried && waves.WaveLaneCountMin <= 32 && waves.WaveLaneCountMax >= 32,
            Relaxed,
        );
        if device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS19,
                (&raw mut filters).cast(),
                size_of_val(&filters) as u32,
            )
            .is_ok()
        {
            POINT_MIP.store(filters.AnisoFilterWithPointMipSupported.as_bool(), Relaxed);
        }
    }
    ENABLED.store(true, std::sync::atomic::Ordering::Release);
}

pub(crate) fn enabled() -> bool {
    ENABLED.load(std::sync::atomic::Ordering::Acquire)
}

pub(crate) fn supports_wave32() -> bool {
    SUPPORTS_WAVE32.load(Relaxed)
}

pub(crate) fn filter(filter: D3D12_FILTER) -> D3D12_FILTER {
    if enabled() && !POINT_MIP.load(Relaxed) && filter.0 & 0x7f == 0x54 {
        D3D12_FILTER(filter.0 | 1)
    } else {
        filter
    }
}

pub(crate) fn raster(desc: &mut D3D12_RASTERIZER_DESC, outputs: bool) {
    if !CONSERVATIVE.load(Relaxed) {
        desc.ConservativeRaster = D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF;
    }
    if outputs {
        desc.ForcedSampleCount = 0;
    }
}

pub(crate) fn state(layout: u32, flags: u32) -> D3D12_RESOURCE_STATES {
    let read = 0xc0 | 0x800;
    let depth = if flags & 2 != 0 { 0x20 } else { 0 };
    let bits = match layout {
        0 | 18 | 24 | 30 | 31 | LAYOUT_UNDEFINED => 0,
        1 | 19 | 25 => read | depth,
        2 => 0x4,
        3 | 20 | 26 => 0x8,
        4 => 0x10,
        5 => 0x20,
        6 | 21 | 27 => read,
        7 | 22 | 28 => 0x800,
        8 | 23 | 29 => 0x400,
        9 => 0x2000,
        10 => 0x1000,
        11 => 0x100_0000,
        _ => crate::host::fail(format_args!(
            "legacy barriers: unsupported texture layout {layout}"
        )),
    };
    D3D12_RESOURCE_STATES(crate::host::legal_for(flags, bits) as i32)
}

fn for_subresources(
    sub: [u32; 6],
    [mips, slices, planes]: [u32; 3],
    mut emit: impl FnMut(u32),
) {
    if sub[1] == 0 {
        if sub[0] == u32::MAX || sub[0] < mips.saturating_mul(slices).saturating_mul(planes) {
            emit(sub[0]);
        }
        return;
    }
    for plane in sub[4]..sub[4].saturating_add(sub[5]).min(planes) {
        for slice in sub[2]..sub[2].saturating_add(sub[3]).min(slices) {
            for mip in sub[0]..sub[0].saturating_add(sub[1]).min(mips) {
                emit(mip + slice * mips + plane * mips * slices);
            }
        }
    }
}

#[cfg(test)]
fn subresources(sub: [u32; 6], shape: [u32; 3]) -> Vec<u32> {
    let mut result = Vec::new();
    for_subresources(sub, shape, |index| result.push(index));
    result
}

// Plane zero exists for every texture. Only ask the driver for the
// plane count when it can affect the range or flat-index validation.
fn texture_shape(sub: [u32; 6], desc: &D3D12_RESOURCE_DESC, full: impl FnOnce() -> [u32; 3]) -> [u32; 3] {
    let mips = u32::from(desc.MipLevels).max(1);
    let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        1
    } else {
        u32::from(desc.DepthOrArraySize).max(1)
    };
    let first = if sub[1] == 0 {
        sub[0] == u32::MAX || sub[0] < mips * slices
    } else {
        sub[4] == 0 && sub[5] <= 1
    };
    if first { [mips, slices, 1] } else { full() }
}

#[test]
fn first_plane_needs_no_driver_query_and_other_planes_keep_their_indices() {
    let mut desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        MipLevels: 4,
        DepthOrArraySize: 3,
        ..Default::default()
    };
    let first = [1, 2, 1, 2, 0, 1];
    let shape = texture_shape(first, &desc, || panic!("unexpected plane query"));
    assert_eq!(subresources(first, shape), [5, 6, 9, 10]);
    let second = [1, 2, 1, 2, 1, 1];
    let shape = texture_shape(second, &desc, || [4, 3, 2]);
    assert_eq!(subresources(second, shape), [17, 18, 21, 22]);
    desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE3D;
    assert_eq!(texture_shape(first, &desc, || unreachable!()), [4, 1, 1]);
    assert_eq!(texture_shape([4, 0, 0, 0, 0, 0], &desc, || [4, 1, 2]), [4, 1, 2]);
}

pub(crate) fn uav() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: ManuallyDrop::new(None),
            }),
        },
    }
}

fn alias(resource: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Aliasing: ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                pResourceBefore: ManuallyDrop::new(None),
                pResourceAfter: unsafe { std::mem::transmute_copy(resource) },
            }),
        },
    }
}

fn transition(
    resource: &ID3D12Resource,
    from: D3D12_RESOURCE_STATES,
    to: D3D12_RESOURCE_STATES,
    sub: u32,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: sub,
                StateBefore: from,
                StateAfter: to,
            }),
        },
    }
}

pub(super) fn record(list: &ID3D12GraphicsCommandList, globals: &[Global], textures: &[Texture]) {
    // The textures stay live for the call. Preserve barrier order,
    // including aliasing and UAV barriers, across fixed-size batches.
    let mut batch: [D3D12_RESOURCE_BARRIER; 32] = std::array::from_fn(|_| Default::default());
    let mut used = 0;
    let mut emit = |barrier| {
        batch[used] = barrier;
        used += 1;
        if used == batch.len() {
            // SAFETY: every entry is initialized and the list is recording.
            unsafe { list.ResourceBarrier(&batch) };
            used = 0;
        }
    };
    if !globals.is_empty() {
        emit(uav());
    }
    for t in textures {
        let Some(resource) = (unsafe { ID3D12Resource::from_raw_borrowed(&t.resource) }) else {
            continue;
        };
        let desc = unsafe { resource.GetDesc() };
        let from = state(t.layout[0], desc.Flags.0 as u32);
        let to = state(t.layout[1], desc.Flags.0 as u32);
        if t.layout[0] == LAYOUT_UNDEFINED || t.flags & 1 != 0 {
            emit(alias(resource));
        }
        if from != to {
            let shape = texture_shape(t.sub, &desc, || crate::resource::shape_of(resource, &desc));
            for_subresources(t.sub, shape, |sub| emit(transition(resource, from, to, sub)));
        } else if from == D3D12_RESOURCE_STATE_UNORDERED_ACCESS {
            emit(uav());
        }
    }
    if used != 0 {
        // SAFETY: only submit the populated prefix on this open list.
        unsafe { list.ResourceBarrier(&batch[..used]) };
    }
}

#[derive(Default)]
pub(crate) struct Buffers {
    states: HashMap<usize, (ID3D12Resource, Option<D3D12_RESOURCE_STATES>)>,
}

fn buffer_state(who: Who, compute: bool) -> D3D12_RESOURCE_STATES {
    match who {
        Who::RootUav | Who::TableUav => D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        Who::CopyDest => D3D12_RESOURCE_STATE_COPY_DEST,
        // Keep compatible reads together. GENERIC_READ also contains index
        // buffer and pixel shader access, both illegal on compute lists.
        _ if compute => {
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
                | D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER
                | D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT
                | D3D12_RESOURCE_STATE_COPY_SOURCE
        }
        _ => D3D12_RESOURCE_STATE_GENERIC_READ,
    }
}

impl Buffers {
    pub(crate) fn clear(&mut self) {
        self.states.clear();
    }

    pub(crate) fn use_buffer(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        buffer: &ID3D12Resource,
        who: Who,
    ) {
        let (_, stored) = self
            .states
            .entry(buffer.as_raw() as usize)
            .or_insert_with(|| {
                let mut heap = D3D12_HEAP_PROPERTIES::default();
                let desc = unsafe { buffer.GetDesc() };
                let ok = unsafe { buffer.GetHeapProperties(Some(&mut heap), None) }.is_ok();
                let track = ok
                    && heap.Type == D3D12_HEAP_TYPE_DEFAULT
                    && desc.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 != 0;
                (buffer.clone(), track.then_some(D3D12_RESOURCE_STATE_COMMON))
            });
        let Some(old) = *stored else { return };
        // SAFETY: this is the open command list recording the transition.
        let next = buffer_state(
            who,
            unsafe { list.GetType() } == D3D12_COMMAND_LIST_TYPE_COMPUTE,
        );
        if old != next {
            unsafe {
                list.ResourceBarrier(&[crate::host::transition(buffer, old, next)]);
            }
            *stored = Some(next);
        }
    }

    pub(crate) fn finish(&mut self, list: &ID3D12GraphicsCommandList) {
        let barriers: Vec<_> = self
            .states
            .drain()
            .filter_map(|(_, (buffer, old))| {
                let old = old?;
                if old == D3D12_RESOURCE_STATE_COMMON {
                    return None;
                }
                Some((buffer, old))
            })
            .collect();
        let transitions: Vec<_> = barriers
            .iter()
            .map(|(buffer, old)| crate::host::transition(buffer, *old, D3D12_RESOURCE_STATE_COMMON))
            .collect();
        if !transitions.is_empty() {
            unsafe {
                list.ResourceBarrier(&transitions);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "run alone, enables the D3D12 debug layer"]
    fn legacy_warp_copy_and_texture_transitions() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
        };
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        unsafe {
            let mut debug: Option<ID3D12Debug> = None;
            D3D12GetDebugInterface(&mut debug).expect("install the D3D12 debug layer");
            debug.expect("D3D12 debug interface").EnableDebugLayer();
            let adapter: IDXGIAdapter = CreateDXGIFactory1::<IDXGIFactory4>()
                .unwrap()
                .EnumWarpAdapter()
                .unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            let info = device
                .cast::<ID3D12InfoQueue>()
                .expect("D3D12 validation queue");
            let alloc: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .unwrap();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .unwrap();
            let make = |desc: &D3D12_RESOURCE_DESC, heap_type, state| {
                let heap = D3D12_HEAP_PROPERTIES {
                    Type: heap_type,
                    CreationNodeMask: 1,
                    VisibleNodeMask: 1,
                    ..Default::default()
                };
                let mut resource: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        desc,
                        state,
                        None,
                        &mut resource,
                    )
                    .unwrap();
                resource.unwrap()
            };
            let buffer_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 256,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let upload = make(
                &buffer_desc,
                D3D12_HEAP_TYPE_UPLOAD,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            let back = make(
                &buffer_desc,
                D3D12_HEAP_TYPE_READBACK,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            let card_desc = D3D12_RESOURCE_DESC {
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..buffer_desc
            };
            let card = make(
                &card_desc,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_STATE_COMMON,
            );
            // Validate the same UAV-to-reader sequence on both list types.
            // A compute list rejects the index and pixel bits of GENERIC_READ.
            for kind in [
                D3D12_COMMAND_LIST_TYPE_DIRECT,
                D3D12_COMMAND_LIST_TYPE_COMPUTE,
            ] {
                let allocator: ID3D12CommandAllocator =
                    device.CreateCommandAllocator(kind).unwrap();
                let check: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, kind, &allocator, None).unwrap();
                let mut tracked = Buffers::default();
                for reader in [Who::RootSrv, Who::TableCbv, Who::Indirect, Who::CopySource] {
                    tracked.use_buffer(&check, &card, Who::RootUav);
                    tracked.use_buffer(&check, &card, reader);
                }
                tracked.finish(&check);
                check.Close().unwrap_or_else(|e| panic!("{kind:?}: {e}"));
            }
            let mut ptr = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut ptr)).unwrap();
            std::ptr::write_bytes(ptr.cast::<u8>(), 0x5a, 256);
            upload.Unmap(0, None);
            let mut tracked = Buffers::default();
            tracked.use_buffer(&list, &card, Who::CopyDest);
            list.CopyBufferRegion(&card, 0, &upload, 0, 256);
            tracked.use_buffer(&list, &card, Who::CopySource);
            list.CopyBufferRegion(&back, 0, &card, 0, 256);
            tracked.finish(&list);
            // Exercise the real GPU argument conversion with two commands,
            // a count buffer and a group cap. Expect local IDs 0,1,0,1.
            let args = make(
                &buffer_desc,
                D3D12_HEAP_TYPE_UPLOAD,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            let bytes = make(
                &buffer_desc,
                D3D12_HEAP_TYPE_READBACK,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            args.Map(0, None, Some(&mut ptr)).unwrap();
            let records = [2u32, 3, 2, 4095, 4096, 4097, 0, 65536, 8191, 8192, 8193];
            std::ptr::copy_nonoverlapping(records.as_ptr(), ptr.cast::<u32>(), records.len());
            // Intentionally nonempty dispatch payloads in all three slots.
            // Only the middle one has a nonzero count, larger than one.
            let slots = [
                0u32, 0, 0, 1, 1, 1, 0, 0,
                3, 0, 0, 1, 1, 1, 1, 1,
                0, 0, 0, 1, 1, 1, 0, 0,
            ];
            std::ptr::copy_nonoverlapping(slots.as_ptr(), ptr.cast::<u32>().add(16), slots.len());
            // Two records at a 12-byte stride, plus a GPU count of one.
            let multi = [4096u32, 1, 1, 4097, 1, 1, 32768, 1, 1, 32768, 1, 1];
            std::ptr::copy_nonoverlapping(multi.as_ptr(), ptr.cast::<u32>().add(40), multi.len());
            args.Unmap(0, None);
            let (root, pso) = crate::mesh_emu::create_prep_pipeline(&device).unwrap();
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&pso);
            let params = [2u32, 4, 4, 8, 0, 8, 1, 0];
            list.SetComputeRoot32BitConstants(0, 8, params.as_ptr().cast(), 0);
            list.SetComputeRootShaderResourceView(1, args.GetGPUVirtualAddress());
            list.SetComputeRootShaderResourceView(2, args.GetGPUVirtualAddress());
            tracked.use_buffer(&list, &card, Who::RootUav);
            list.SetComputeRootUnorderedAccessView(3, card.GetGPUVirtualAddress());
            list.Dispatch(1, 1, 1);
            let read = D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
            list.ResourceBarrier(&[crate::host::transition(&card, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, read)]);
            list.ResourceBarrier(&[crate::host::transition(&card, read, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
            tracked.use_buffer(&list, &card, Who::CopySource);
            list.CopyBufferRegion(&bytes, 0, &card, 0, 32);
            list.CopyBufferRegion(&bytes, 32, &card, crate::mesh_emu::ARG_BYTES, 16);
            tracked.finish(&list);
            // Single-record continuation, counted records spanning a
            // chunk, and invalid or zero X. Record all before readback.
            let cases = [
                [1u32, 4, 4096, 8, 12, 0, 0, 1],
                [1, 4, 4096, 8, 16, 0, 0, 1],
                [1, 4, 4096, 8, 20, 0, 0, 1],
                [2, 4, 4, 8, 0, 8, 1, 1],
                [2, 4, 4, 8, 24, 8, 1, 1],
                [1, 4, 4096, 8, 20, 0, 0, 0],
                [1, 4, 8192, 8, 20, 0, 0, 0],
                [1, 4, 8192, 8, 32, 0, 0, 1],
                [1, 4, 8192, 8, 36, 0, 0, 1],
                [1, 4, 8192, 8, 40, 0, 0, 1],
                [1, 4, 8192, 0x80000008, 40, 0, 0, 1],
                [1, 12, 4, 8, 0, 4, crate::mesh_emu::PAIR_ARGS, 0],
                [1, 12, 4096, 0x80000008, 20, 12, crate::mesh_emu::PAIR_ARGS, 1],
                [1, 12, 4096, 8, 28, 20, crate::mesh_emu::PAIR_ARGS, 1],
                // Per-record commands with and without a count buffer. A
                // later batch must subtract records already consumed.
                [2, 12, 8192, 128, 160, 8, 3, 0],
                [2, 12, 8192, 128, 160, 8, 4, 0],
                [2, 12, 65535, 128, 184, 8, 3, 0],
                [2, 12, 65535, 128, 184, 8, 4, 0],
                [2, 12, 4096, 128, 160, 164, 4, 1],
                [2, 12, 4096, 128, 160, 8, 5, 1],
                [2, 12, 4096, 128, 160, 8, 6, 1],
                [2, 12, 4096, 128, 160, 8, 3, 1],
                [2, 4, 4096, 8, 24, 8, 3, 1],
            ];
            let result = make(
                &D3D12_RESOURCE_DESC { Width: 128 * cases.len() as u64, ..buffer_desc },
                D3D12_HEAP_TYPE_READBACK,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            for (i, params) in cases.iter().enumerate() {
                tracked.use_buffer(&list, &card, Who::RootUav);
                list.SetComputeRoot32BitConstants(0, 8, params.as_ptr().cast(), 0);
                list.Dispatch(1, 1, 1);
                tracked.use_buffer(&list, &card, Who::CopySource);
                list.CopyBufferRegion(&result, 128 * i as u64, &card, 0, 128);
            }
            tracked.finish(&list);
            // A failed compute bind must consume neither draw and restore
            // both scratch resources for the next pair. Check both X words,
            // including the unaligned-within-a-root-view second record.
            use crate::mesh_emu::{Scratch, pairs::{Layout, Phase}};
            let pair_output = make(
                &D3D12_RESOURCE_DESC { Width: 64 << 20, ..card_desc },
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_STATE_COMMON,
            );
            let mut scratch = Scratch::with_buffers(&device, pair_output, card.clone()).unwrap();
            // Provide the second output on this fixture's WARP device.
            let second = make(
                &D3D12_RESOURCE_DESC { Width: 64 << 20, ..card_desc },
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_STATE_COMMON,
            );
            scratch.set_test_pair_output(second);
            let base = args.GetGPUVirtualAddress();
            for _ in 0..2 {
                let mut phases = Vec::new();
                let ran = scratch.record_pair(
                    &list,
                    [base, base + 4],
                    Layout { group_bytes: 16384, primitives: 8, output_uav: 0, vertices_srv: 0 },
                    |phase| {
                        phases.push(phase);
                        phase != Phase::Compute
                    },
                );
                assert!(!ran);
                assert!(phases == [Phase::Prepare, Phase::Compute]);
            }
            tracked.use_buffer(&list, &card, Who::CopySource);
            list.CopyBufferRegion(&bytes, 64, &card, 0, 64);
            tracked.finish(&list);
            // Exercise the indexed producer on two groups including edge flags,
            // culls, an out-of-range vertex and a non-finite position.
            let mesh = make(&buffer_desc, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut data = [0u32; 32];
            for group in [0, 16] {
                data[group] = 0x200 | (1 << 10) | (2 << 20);
                data[group + 1] = 0x8000_0000;
                data[group + 2] = 3;
                data[group + 3] = 1 | (1 << 10) | (1 << 20);
            }
            data[16 + 4] = f32::NAN.to_bits();
            mesh.Map(0, None, Some(&mut ptr)).unwrap();
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u32>(), data.len());
            mesh.Unmap(0, None);
            let (ir, ip) = crate::mesh_emu::create_mesh_pipeline(
                &device, crate::mesh_emu::indexed::SOURCE).unwrap();
            tracked.use_buffer(&list, &card, Who::RootUav);
            list.SetComputeRootSignature(&ir);
            list.SetPipelineState(&ip);
            let layout = [64u32, 4, 3, 16, 16, 0, 0, 0];
            list.SetComputeRoot32BitConstants(0, 8, layout.as_ptr().cast(), 0);
            list.SetComputeRootShaderResourceView(1, mesh.GetGPUVirtualAddress());
            list.SetComputeRootUnorderedAccessView(3, card.GetGPUVirtualAddress());
            list.Dispatch(2, 1, 1);
            tracked.use_buffer(&list, &card, Who::CopySource);
            list.CopyBufferRegion(&bytes, 128, &card, 0, 96);
            tracked.finish(&list);

            // Exercise the same per-slot count gate used for dispatch, index
            // conversion and raster. A zero payload would hide a missing gate.
            use crate::host::transition;
            let (gate_root, gate_pso) = crate::mesh_emu::create_mesh_pipeline(&device, r#"
                RWByteAddressBuffer hits : register(u0);
                [numthreads(1,1,1)]
                void main() { uint old; hits.InterlockedAdd(0, 1, old); }
            "#).unwrap();
            let common = D3D12_RESOURCE_STATE_COMMON;
            let copy = D3D12_RESOURCE_STATE_COPY_DEST;
            let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            let input = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE | D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT;
            let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
            scratch.enable_test_counts();
            list.ResourceBarrier(&[
                transition(&card, common, copy),
                transition(&scratch.output, common, copy),
            ]);
            list.CopyBufferRegion(&card, 0, &args, 64, 96);
            list.CopyBufferRegion(&scratch.output, 0, &args, 64, 4);
            list.ResourceBarrier(&[
                transition(&card, copy, input),
                transition(&scratch.output, copy, uav),
            ]);
            list.SetComputeRootSignature(&gate_root);
            list.SetPipelineState(&gate_pso);
            list.SetComputeRootUnorderedAccessView(3, scratch.output.GetGPUVirtualAddress());
            for offset in [12, 44, 76] {
                scratch.execute(&list, &scratch.dispatch, offset);
            }
            list.ResourceBarrier(&[
                transition(&card, input, common),
                transition(&scratch.output, uav, source),
            ]);
            list.CopyBufferRegion(&bytes, 224, &scratch.output, 0, 4);
            list.ResourceBarrier(&[transition(&scratch.output, source, common)]);
            let texture_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 32,
                Height: 32,
                MipLevels: 2,
                DepthOrArraySize: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ..Default::default()
            };
            let src = make(&texture_desc, D3D12_HEAP_TYPE_DEFAULT, state(0, 0));
            let dst = make(&texture_desc, D3D12_HEAP_TYPE_DEFAULT, state(0, 0));
            let barrier = |resource: &ID3D12Resource, from, to| Texture {
                sync: [1, 1],
                access: [0, 0],
                layout: [from, to],
                resource: resource.as_raw(),
                sub: super::super::WHOLE,
                flags: 0,
            };
            record(
                &list,
                &[super::super::FULL],
                &[barrier(&src, 0, 7), barrier(&dst, 0, 8)],
            );
            list.CopyResource(&dst, &src);
            record(&list, &[], &[barrier(&src, 7, 0), barrier(&dst, 8, 1)]);
            record(&list, &[], &[barrier(&dst, 1, 0)]);
            list.Close().unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let cmd: ID3D12CommandList = list.cast().unwrap();
            queue.ExecuteCommandLists(&[Some(cmd)]);
            queue.Signal(&fence, 1).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while fence.GetCompletedValue() < 1 {
                device.GetDeviceRemovedReason().unwrap();
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            device.GetDeviceRemovedReason().unwrap();
            ptr = std::ptr::null_mut();
            back.Map(0, None, Some(&mut ptr)).unwrap();
            assert_eq!(
                std::slice::from_raw_parts(ptr.cast::<u8>(), 256),
                &[0x5a; 256]
            );
            back.Unmap(0, None);
            bytes.Map(0, None, Some(&mut ptr)).unwrap();
            let words = std::slice::from_raw_parts(ptr.cast::<u32>(), 12);
            assert_eq!(&words[..3], &[4, 1, 1]);
            assert_eq!(&words[4..], &[96, 1, 0, 0, 0, 1, 0, 1]);
            let pair = std::slice::from_raw_parts(ptr.cast::<u32>().add(16), 16);
            assert_eq!(&pair[..3], &[2, 1, 1]);
            assert_eq!(&pair[4..11], &[48, 1, 0, 0, 3, 1, 1]);
            assert_eq!(&pair[12..], &[72, 1, 0, 0]);
            let indices = std::slice::from_raw_parts(ptr.cast::<u32>().add(32), 24);
            assert_eq!(indices[..3], [0, 1, 2]);
            assert_eq!(indices[3..9], [0x7fff_ffff; 6]);
            assert_eq!(indices[9..12], [1; 3]);
            assert_eq!(indices[12..21], [0x7fff_ffff; 9]);
            assert_eq!(indices[21..], [4; 3]);
            assert_eq!(*ptr.cast::<u32>().add(56), 1, "only the middle slot can run");
            bytes.Unmap(0, None);
            result.Map(0, None, Some(&mut ptr)).unwrap();
            let results = std::slice::from_raw_parts(ptr.cast::<u32>(), cases.len() * 32);
            let expected: [&[u32]; 23] = [
                &[4095, 0], &[4096, 0], &[4096, 1], &[4, 1], &[0, 0], &[4096], &[4097],
                &[8191, 0], &[8192, 0], &[8192, 1], &[8192, 1],
                &[2, 3], &[4096, 1, 4095, 0], &[0, 0, 4096, 1],
                &[4096, 4097], &[4096, 4097], &[32768, 32768], &[32768, 32768],
                &[4096, 0, 0, 0], &[4096, 0, 0, 0], &[0, 0, 0, 0],
                &[4096, 0, 4096, 1], &[0, 0, 0, 0],
            ];
            assert_eq!(expected.len(), cases.len());
            for (i, (words, groups)) in results.chunks_exact(32).zip(expected).enumerate() {
                for j in 0..groups.len() {
                    let at = j * 8;
                    assert_eq!(&words[at..at + 3], &[groups[j], 1, 1], "case {i} chunk {j}");
                    let vertices = groups[j] * (cases[i][3] & 0x7fff_ffff) * 3;
                    if cases[i][3] >> 31 != 0 {
                        assert_eq!(&words[at + 3..at + 8], &[vertices, 1, 0, 0, 0]);
                    } else {
                        assert_eq!(&words[at + 4..at + 8], &[vertices, 1, 0, 0]);
                    }
                }
                if i == 3 {
                    assert_eq!(&words[16..21], &[0, 1, 0, 1, 2]);
                }
            }
            result.Unmap(0, None);
            for i in 0..info.GetNumStoredMessages() {
                let mut size = 0;
                if info.GetMessage(i, None, &mut size).is_err() || size == 0 {
                    continue;
                }
                let mut storage = vec![0u64; size.div_ceil(8)];
                let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
                info.GetMessage(i, Some(message), &mut size).unwrap();
                let message = &*message;
                let body =
                    std::slice::from_raw_parts(message.pDescription, message.DescriptionByteLength);
                assert!(
                    message.Severity.0 > D3D12_MESSAGE_SEVERITY_ERROR.0,
                    "{}",
                    String::from_utf8_lossy(body)
                );
            }
        }
    }

    #[test]
    fn legacy_layouts_and_ranges() {
        assert_eq!(state(0, 0), D3D12_RESOURCE_STATE_COMMON);
        assert_eq!(state(31, 0), D3D12_RESOURCE_STATE_COMMON);
        assert_eq!(state(u32::MAX, 0), D3D12_RESOURCE_STATE_COMMON);
        assert_eq!(state(2, 1), D3D12_RESOURCE_STATE_RENDER_TARGET);
        assert_eq!(state(20, 4), D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        assert_eq!(state(8, 0), D3D12_RESOURCE_STATE_COPY_DEST);
        assert_eq!(state(22, 0), D3D12_RESOURCE_STATE_COPY_SOURCE);
        assert_eq!(state(19, 2).0, 0x8e0);
        assert_eq!(state(19, 8).0, 0x800);
        assert_eq!(
            subresources([u32::MAX, 0, 0, 0, 0, 0], [4, 3, 2]),
            [u32::MAX]
        );
        assert_eq!(
            subresources([1, 2, 1, 2, 1, 1], [4, 3, 2]),
            [17, 18, 21, 22]
        );
        assert!(subresources([24, 0, 0, 0, 0, 0], [4, 3, 2]).is_empty());
        assert_eq!(
            buffer_state(Who::RootUav, false),
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS
        );
        assert_eq!(
            buffer_state(Who::CopyDest, true),
            D3D12_RESOURCE_STATE_COPY_DEST
        );
        assert_eq!(
            buffer_state(Who::Indirect, false),
            D3D12_RESOURCE_STATE_GENERIC_READ
        );
        let compute = buffer_state(Who::RootSrv, true);
        assert_eq!(
            compute.0
                & (D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE | D3D12_RESOURCE_STATE_INDEX_BUFFER)
                    .0,
            0
        );
        assert!(compute.contains(D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE));
        assert!(compute.contains(D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT));
    }
}
