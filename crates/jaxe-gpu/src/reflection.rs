// Adapted for Jaxe from xmorvay/Morfin 596682cc (GPL-3.0), 2026-12-16.
//! Spatial outlier rejection between the spatial filter and the opaque
//! temporal resolve. The Radeon and hybrid passes share the same dispatch
//! and scratch image. Never sample the composite or albedo.
//! See jaxe-shader/src/emit/by_hash/reflection_code.rs for the producer/consumer pair.
pub(crate) mod convert;
use crate::{barriers, host::HostList, resource::HostTexture};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_RDNA_REFLECTIONS").as_deref() == Ok("1"))
        && jaxe_shader::emit::host_is_amd()
}

const COLOR: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
const PACKED: DXGI_FORMAT = DXGI_FORMAT_R11G11B10_FLOAT;
const HIT: DXGI_FORMAT = DXGI_FORMAT_R16_FLOAT;

pub(crate) fn track_resources() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_REFLECTION_TRACK").as_deref() == Ok("1"))
}

fn eligible(d: &D3D12_RESOURCE_DESC, size: [u32; 2], format: DXGI_FORMAT) -> bool {
    d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && d.Format == format
        && d.Width == u64::from(size[0])
        && d.Height == size[1]
        && d.SampleDesc.Count == 1
        && d.MipLevels == 1
        && d.DepthOrArraySize == 1
        && d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
        && !d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Spatial,
    Resolve,
}

#[derive(Clone, Copy)]
pub(crate) enum Work<'a> {
    Direct([u32; 3]),
    Indirect(Args<'a>),
}

impl<'a> Work<'a> {
    pub(crate) fn indirect(
        buffer: &'a ID3D12Resource,
        offset: u64,
        max: u32,
        count: Option<u64>,
        stride: u32,
    ) -> Option<Self> {
        (max == 1 && count.is_none() && stride >= 12 && stride.is_multiple_of(4))
            .then_some(Self::Indirect(Args(buffer, offset)))
    }

    pub(crate) fn args(self) -> Option<Args<'a>> {
        match self {
            Self::Direct(_) => None,
            Self::Indirect(args) => Some(args),
        }
    }

    pub(crate) fn role(self, hash: &str, same_list: bool) -> Option<Role> {
        if let Self::Direct(groups) = self
            && groups.contains(&0)
        {
            return None;
        }
        // Both Jaxe spatial variants bind the same packed pair at entries 9/10.
        match hash {
            "63381c3250b287fa" | "ff6fdf23ce0b9048" => Some(Role::Spatial),
            "71883e40620a567a" if same_list => Some(Role::Resolve),
            _ => None,
        }
    }
}

// Single-record ExecuteIndirect. Read the bounded record the host executes,
// including the first split record (later parts can only have smaller x).
// No count-buffer or multi-record inference from a CPU-side maximum.
#[derive(Clone, Copy)]
pub(crate) struct Args<'a>(&'a ID3D12Resource, u64);

struct Gate {
    buffer: Arc<ID3D12Resource>,
    mask: u32,
}

impl Gate {
    fn new(list: &HostList) -> Option<Self> {
        static POOL: Mutex<Vec<Arc<ID3D12Resource>>> = Mutex::new(Vec::new());
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        let buffer = if let Some(b) = pool.iter().find(|b| Arc::strong_count(b) == 1) {
            b.clone()
        } else {
            if pool.len() >= 16 {
                return None;
            }
            let b = Arc::new(crate::host::host()?.uav_buffer(crate::hostmem::Pool::Bind, 32)?);
            pool.push(b.clone());
            b
        };
        // Even a dropped pair may have a pending snapshot on the GPU.
        list.hold(Box::new(buffer.clone()));
        Some(Self { buffer, mask: 0 })
    }

    fn snapshot(&mut self, list: &HostList, Args(src, at): Args<'_>, second: bool) -> bool {
        // SAFETY: the source belongs to this recording and is retained below.
        let d = unsafe { src.GetDesc() };
        if d.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER
            || at % 4 != 0
            || at.checked_add(12).is_none_or(|end| end > d.Width)
        {
            return false;
        }
        let offset = if second { 12 } else { 0 };
        self.mask |= if second { 2 } else { 1 };
        list.keep(src);

        // The title and clamp barriers order indirect fetches, not copy reads.
        barriers::buffer_wait(
            list,
            src,
            [
                barriers::SYNC_ALL,
                barriers::SYNC_COPY | barriers::SYNC_EXECUTE_INDIRECT,
            ],
            [barriers::ACCESS_COMMON, barriers::ACCESS_COMMON],
        );

        // SAFETY: disjoint 12-byte regions in our private 32-byte buffer.
        unsafe {
            list.list
                .CopyBufferRegion(self.buffer.as_ref(), offset, src, at, 12);
        }
        // The source may be reused by an argument writer after ExecuteIndirect.
        barriers::buffer_wait(
            list,
            src,
            [barriers::SYNC_COPY, barriers::SYNC_ALL],
            [barriers::ACCESS_COPY_SOURCE, barriers::ACCESS_COMMON],
        );
        true
    }

    fn begin(&self, list: &HostList, pass: &Pass) {
        let b = self.buffer.as_ref();
        barriers::buffer_wait(
            list,
            b,
            [barriers::SYNC_COPY, barriers::SYNC_COMPUTE_SHADING],
            [
                barriers::ACCESS_COPY_DEST,
                barriers::ACCESS_UNORDERED_ACCESS,
            ],
        );
        // SAFETY: the list holds this unique slot through retirement.
        unsafe {
            list.list.SetComputeRootSignature(&pass.root);
            list.list.SetPipelineState(&pass.pso);
            list.list
                .SetComputeRootUnorderedAccessView(0, b.GetGPUVirtualAddress());
            list.list.SetComputeRoot32BitConstant(1, self.mask, 0);
            list.list.Dispatch(1, 1, 1);
            // PREDICATION and INDIRECT_ARGUMENT share the same sync/access bits.
            barriers::buffer_wait(
                list,
                b,
                [
                    barriers::SYNC_COMPUTE_SHADING,
                    barriers::SYNC_EXECUTE_INDIRECT,
                ],
                [
                    barriers::ACCESS_UNORDERED_ACCESS,
                    barriers::ACCESS_INDIRECT_ARGUMENT,
                ],
            );
            list.list
                .SetPredication(b, 24, D3D12_PREDICATION_OP_EQUAL_ZERO);
        }
    }

    fn end(&self, list: &HostList) {
        // SAFETY: no other pass on the list installs predication. Restore
        // unconditional execution before the original temporal resolve.
        unsafe {
            list.list
                .SetPredication(None, 0, D3D12_PREDICATION_OP_EQUAL_ZERO)
        };
    }
}

const CHECK: &str = r#"
RWByteAddressBuffer args : register(u0);
cbuffer Mode : register(b0) { uint mask; };
[RootSignature("UAV(u0), RootConstants(num32BitConstants=1,b0)")]
[numthreads(1,1,1)]
void main() {
    bool spatial = (mask & 1) == 0 || all(args.Load3(0) != 0);
    bool resolve = (mask & 2) == 0 || all(args.Load3(12) != 0);
    args.Store2(24, uint2(spatial && resolve ? 1u : 0u, 0u));
}
"#;

pub(crate) fn table_texture(table: u64, word: u32, producer: bool) -> Option<Arc<HostTexture>> {
    use crate::descriptor::View;
    if table == 0 {
        return None;
    }
    let view = crate::descriptor::view(table.checked_add(u64::from(word) * 4)?)?;
    let (resource, desc) = match (
        producer,
        crate::descriptor::host::placed_texture(&view).unwrap_or(view),
    ) {
        (true, View::Unordered(r, 0, d)) | (false, View::Shader(r, d)) => (r, d),
        _ => return None,
    };

    let copy = crate::resource::host_copy_made(resource as crate::object::This)?;
    // A typeless reinterpretation or packed integer view is not radiance.
    if let Some(words) = desc {
        // SAFETY: the live host copy owns the D3D12 resource.
        let format = unsafe { copy.texture.GetDesc() }.Format.0 as u32;
        if words[if producer { 2 } else { 4 }] != 0
            || crate::resource::pc_format(words[0]) != format
        {
            return None;
        }
    }
    Some(copy)
}

// Both programs read scene depth at table 0, descriptor 56. This is a
// typeless resource with a typed depth SRV, unlike the colour pair.
pub(crate) fn scene_depth(
    table: u64,
    used: &[jaxe_shader::UsedResource],
) -> Option<Arc<HostTexture>> {
    use crate::descriptor::{self, View};
    use jaxe_shader::{ResourceType, RootType};
    const WORD: u32 = 56 * 8;
    if table == 0
        || !used.iter().any(|u| {
            u.kind == ResourceType::Srv
                && u.root == RootType::Table
                && (u.slot, u.table_offset_dwords) == (0, WORD)
        })
    {
        return None;
    }
    let view = descriptor::view(table.checked_add(u64::from(WORD) * 4)?)?;
    let View::Shader(resource, Some(words)) =
        descriptor::host::placed_texture(&view).unwrap_or(view)
    else {
        return None;
    };
    let copy = crate::resource::host_copy_made(resource as crate::object::This)?;
    // SAFETY: the retained copy owns the resource.
    let d = unsafe { copy.texture.GetDesc() };
    let format = depth_format(d.Format)?;
    (words[1] == D3D12_SRV_DIMENSION_TEXTURE2D.0 as u32
        && words[4] == 0
        && words[6] == 0
        && crate::resource::pc_format(words[0]) == format.0 as u32)
        .then_some(copy)
}

fn depth_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_R32G8X24_TYPELESS => Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS),
        DXGI_FORMAT_R24G8_TYPELESS => Some(DXGI_FORMAT_R24_UNORM_X8_TYPELESS),
        DXGI_FORMAT_R32_TYPELESS => Some(DXGI_FORMAT_R32_FLOAT),
        _ => None,
    }
}

// The packed guide has a full-sized allocation even when the producer
// only writes one hit per 2x2 color block. Use the actual radiance SRV
// extent (t1+8), never the allocation's aspect ratio or a hit histogram.
fn guide_shift(screen: [u32; 2], input: [u32; 2]) -> Option<u32> {
    if input.contains(&0) {
        return None;
    }
    if input == screen {
        Some(0)
    } else if input == screen.map(|v| v.div_ceil(2)) {
        Some(1)
    } else {
        None
    }
}

pub(crate) struct Pair {
    frame: u64,
    gate: Option<Gate>,
    color: Weak<HostTexture>,
    hit: Weak<HostTexture>,
    depth: Option<Weak<HostTexture>>,
    guide_shift: u32,
    size: [u32; 2],
}

impl Pair {
    pub(crate) fn overlaps(&self, tex: &Arc<HostTexture>) -> bool {
        self.color.ptr_eq(&Arc::downgrade(tex)) || self.hit.ptr_eq(&Arc::downgrade(tex))
    }

    // Slot 1, word 56 is the existing RR hit-distance guide. Require exactly
    // one other matching full-resolution floating-point colour UAV.
    pub(crate) fn from_outputs(
        outputs: impl Iterator<Item = (u8, u32, Arc<HostTexture>)>,
        radiance: Option<[u32; 2]>,
        depth: Option<&Arc<HostTexture>>,
    ) -> Option<Self> {
        let outputs: Vec<_> = outputs.collect();
        let unique = |word| {
            let mut found = outputs
                .iter()
                .filter(|(slot, w, _)| *slot == 1 && *w == word);
            let tex = &found.next()?.2;
            found.next().is_none().then_some(tex)
        };
        // Require Jaxe's exact packed radiance + guide pair or the original
        // typed Morfin guide. Never infer a guide from its size alone.
        let (color, hit) = if let (Some(c), Some(h)) = (unique(72), unique(80)) {
            // SAFETY: the retained textures own both descriptors.
            let (cd, hd) = unsafe { (c.texture.GetDesc(), h.texture.GetDesc()) };
            let size = [u32::try_from(cd.Width).ok()?, cd.Height];
            if !eligible(&cd, size, PACKED) || !eligible(&hd, size, COLOR) {
                return None;
            }
            (c, h)
        } else {
            // The final-light pass only targets the known packed layout.
            if depth.is_some() {
                return None;
            }
            let h = unique(56)?;
            let hd = unsafe { h.texture.GetDesc() };
            let size = [u32::try_from(hd.Width).ok()?, hd.Height];
            if !(eligible(&hd, size, HIT) || eligible(&hd, size, DXGI_FORMAT_R32_FLOAT)) {
                return None;
            }
            let mut colors = outputs
                .iter()
                .filter(|(_, _, c)| eligible(&unsafe { c.texture.GetDesc() }, size, COLOR));
            let c = &colors.next()?.2;
            if colors.next().is_some() {
                return None;
            }
            (c, h)
        };
        let cd = unsafe { color.texture.GetDesc() };
        let size = [u32::try_from(cd.Width).ok()?, cd.Height];
        static LEGACY: OnceLock<bool> = OnceLock::new();
        let legacy =
            *LEGACY.get_or_init(|| std::env::var("JAXE_GUIDE_LEGACY").as_deref() == Ok("1"));
        let guide_shift = if cd.Format == PACKED && !legacy {
            guide_shift(size, radiance?)?
        } else {
            0
        };
        Some(Self {
            guide_shift,
            frame: crate::queue::presented(),
            gate: None,
            color: Arc::downgrade(color),
            hit: Arc::downgrade(hit),
            depth: depth.map(Arc::downgrade),
            size: [cd.Width as u32, cd.Height],
        })
    }

    pub(crate) fn snapshot(
        mut self,
        list: &HostList,
        args: Option<Args<'_>>,
        second: bool,
    ) -> Option<Self> {
        if let Some(args) = args {
            if self.gate.is_none() {
                self.gate = Some(Gate::new(list)?);
            }
            if !self.gate.as_mut()?.snapshot(list, args, second) {
                return None;
            }
        }
        Some(self)
    }

    pub(crate) fn resolve(
        self,
        list: &HostList,
        inputs: impl Iterator<Item = (u8, u32, Arc<HostTexture>)>,
        depth: Option<&Arc<HostTexture>>,
    ) -> bool {
        if self.frame != crate::queue::presented() {
            return false;
        }
        let (Some(color), Some(hit)) = (self.color.upgrade(), self.hit.upgrade()) else {
            return false;
        };
        let mut matched = [false; 2];
        let mut signed = false;
        for (slot, word, tex) in inputs {
            // veloce 7ce29ce6: the full-resolution signed guide is the
            // resolve's slot 1 word 16, never the half-resolution miss map.
            signed |= (slot, word) == (1, 16)
                && Arc::ptr_eq(&tex, &hit)
                && unsafe { tex.texture.GetDesc() }.Format == COLOR;
            matched[0] |=
                Arc::ptr_eq(&tex, &color) && (self.depth.is_none() || (slot, word) == (1, 104));
            matched[1] |= Arc::ptr_eq(&tex, &hit);
        }
        if matched != [true, true] || color.rest().is_some() || hit.rest().is_some() {
            return false;
        }
        let (Some(layout), Some(hit_layout)) =
            (list.layout_of_now(&color, 0), list.layout_of_now(&hit, 0))
        else {
            return false;
        };
        // Require an explicit read layout. A common layout alone is not
        // evidence of a transition from the preceding UAV writes.
        if ![layout, hit_layout].into_iter().all(|l| {
            l != barriers::LAYOUT_COMMON && barriers::holds(l, barriers::ACCESS_SHADER_RESOURCE)
        }) {
            return false;
        }
        // Xiaohu uses scene depth, never the reflection hit distance. Require
        // the same depth plane on both sides of the spatial/resolve boundary.
        let guide = match (&self.depth, depth) {
            (None, None) => Guide::Hit {
                signed,
                shift: self.guide_shift,
            },
            (Some(producer), Some(scene)) if signed && producer.ptr_eq(&Arc::downgrade(scene)) => {
                // SAFETY: both resources remain live through recording.
                let d = unsafe { scene.texture.GetDesc() };
                let Some(format) = depth_format(d.Format) else {
                    return false;
                };
                if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
                    || d.Width != u64::from(self.size[0])
                    || d.Height != self.size[1]
                    || d.SampleDesc.Count != 1
                    || d.DepthOrArraySize != 1
                    || d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
                    || scene.rest().is_some()
                {
                    return false;
                }
                Guide::Scene(format)
            }
            _ => return false,
        };
        match record(
            list,
            &color.texture,
            &depth.unwrap_or(&hit).texture,
            self.size,
            layout,
            self.gate.as_ref(),
            guide,
        ) {
            Ok(()) => {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| {
                    if depth.is_some() {
                        tracing::info!(size = ?self.size, "hybrid final-light despeckle recorded");
                    } else {
                        tracing::info!(size = ?self.size, "Radeon reflection filter recorded");
                    }
                });
                true
            }
            Err(why) => {
                static WARN: std::sync::Once = std::sync::Once::new();
                WARN.call_once(|| tracing::warn!(%why, "radiance filter skipped"));
                false
            }
        }
    }
}

pub(crate) struct Pass {
    pub(crate) root: ID3D12RootSignature,
    pub(crate) pso: ID3D12PipelineState,
}

pub(crate) fn build(device: &ID3D12Device, source: &str) -> Result<Pass, String> {
    let code = crate::host::compile(
        source,
        windows::core::s!("main"),
        windows::core::s!("cs_5_1"),
    )
    .map_err(|e| e.to_string())?;
    // SAFETY: the shader carries its root signature. The descriptor borrows
    // the root and bytecode until creation returns.
    unsafe {
        let root: ID3D12RootSignature = device
            .CreateRootSignature(0, &code)
            .map_err(|e| e.to_string())?;
        let pso = device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            })
            .map_err(|e| e.to_string())?;
        Ok(Pass { root, pso })
    }
}

// One scratch texture per in-flight list. Never alias across queues.
// A size change releases idle old textures and lists retain busy ones.
fn scratch(
    device: &ID3D12Device,
    size: [u32; 2],
    format: DXGI_FORMAT,
) -> Result<Arc<ID3D12Resource>, String> {
    type Pool = ([u32; 3], Vec<Arc<ID3D12Resource>>);
    static POOL: Mutex<Pool> = Mutex::new(([0, 0, 0], Vec::new()));
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    let key = [size[0], size[1], format.0 as u32];
    if pool.0 != key {
        *pool = (key, Vec::new());
    }
    if let Some(t) = pool.1.iter().find(|t| Arc::strong_count(t) == 1) {
        return Ok(t.clone());
    }
    // Bound the retained scratch allocation to 96 MiB across slots.
    let bytes = u64::from(size[0]) * u64::from(size[1]) * if format == PACKED { 4 } else { 8 };
    if pool.1.len() >= 3 || bytes * (pool.1.len() as u64 + 1) > 96 << 20 {
        return Err("all scratch textures busy".into());
    }
    let tex = Arc::new(convert::create_texture(device, size, format).map_err(|e| e.to_string())?);
    pool.1.push(tex.clone());
    Ok(tex)
}

fn filter_source(signed: bool, stats: bool, shift: u32) -> String {
    format!(
        "#define GUIDE_SHIFT {shift}\n{}{}{}",
        if signed {
            "#define FULL_SIGNED 1\n"
        } else {
            ""
        },
        if stats {
            "#define FILTER_STATS 1\n"
        } else {
            ""
        },
        include_str!("reflection.hlsl")
    )
}

const DESPECKLE: &str = include_str!("reflection/despeckle.hlsl");

#[derive(Clone, Copy)]
enum Guide {
    Hit { signed: bool, shift: u32 },
    Scene(DXGI_FORMAT),
}

fn record(
    list: &HostList,
    color: &ID3D12Resource,
    guide_image: &ID3D12Resource,
    size: [u32; 2],
    layout: u32,
    gate: Option<&Gate>,
    guide: Guide,
) -> Result<(), String> {
    static PASSES: [OnceLock<Result<Pass, String>>; 8] = [const { OnceLock::new() }; 8];
    let device = &crate::host::host().ok_or("no device")?.device;
    static OPTIONS: OnceLock<(bool, bool)> = OnceLock::new();
    let (enable, stats) = *OPTIONS.get_or_init(|| {
        (
            std::env::var("JAXE_SIGNED_GUIDE").as_deref() == Ok("1"),
            std::env::var("JAXE_FILTER_STATS").as_deref() == Ok("1"),
        )
    });
    let counter =
        if matches!(guide, Guide::Hit { .. }) && stats && crate::lighting_probe::chain_enabled() {
            Gate::new(list)
        } else {
            None
        };
    let pass = match guide {
        Guide::Hit { signed, shift } => {
            let signed = signed && enable;
            PASSES[usize::from(signed) + 2 * usize::from(counter.is_some()) + 4 * shift as usize]
                .get_or_init(|| {
                    tracing::info!(
                        signed,
                        stats = counter.is_some(),
                        guide_shift = shift,
                        "AMD resolve guide binding verified by resource and slot"
                    );
                    build(device, &filter_source(signed, counter.is_some(), shift))
                })
        }
        Guide::Scene(_) => {
            static FINAL: OnceLock<Result<Pass, String>> = OnceLock::new();
            FINAL.get_or_init(|| build(device, DESPECKLE))
        }
    }
    .as_ref()
    .map_err(Clone::clone)?;
    static CHECK_PASS: OnceLock<Result<Pass, String>> = OnceLock::new();
    let check = gate
        .map(|g| {
            CHECK_PASS
                .get_or_init(|| build(device, CHECK))
                .as_ref()
                .map(|p| (g, p))
                .map_err(Clone::clone)
        })
        .transpose()?;
    let temp = scratch(device, size, unsafe { color.GetDesc() }.Format)?;
    let (heap, slot) = convert::views_slot(list, device).map_err(|e| e.to_string())?;
    if let Some(c) = &counter {
        static ZERO: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
        let zero = ZERO
            .get_or_init(|| {
                let (src, ptr) =
                    crate::host::host()?.upload_buffer(crate::hostmem::Pool::Bind, 16)?;
                // SAFETY: exclusive mapped 16-byte upload, immutable thereafter.
                unsafe {
                    ptr.write_bytes(0, 16);
                    src.Unmap(0, None);
                }
                Some(src)
            })
            .as_ref()
            .ok_or("counter initialization unavailable")?;
        // Outside predication, so skipped dispatches read back a zero ran flag.
        unsafe {
            list.list
                .CopyBufferRegion(c.buffer.as_ref(), 0, zero, 0, 16);
        }
        barriers::buffer_wait(
            list,
            &c.buffer,
            [barriers::SYNC_COPY, barriers::SYNC_COMPUTE_SHADING],
            [
                barriers::ACCESS_COPY_DEST,
                barriers::ACCESS_UNORDERED_ACCESS,
            ],
        );
    }
    list.keep(&heap);
    list.keep(color);
    list.keep(guide_image);
    list.hold(Box::new(temp.clone()));
    let [write, read] = barriers::srv_to_uav_around(&temp);
    let all = [u32::MAX, 0, 0, 0, 0, 0];
    let [to_src, from_src] =
        barriers::around(&temp, all, read.layout[1], barriers::ACCESS_COPY_SOURCE);
    let [to_dst, from_dst] = barriers::around(color, all, layout, barriers::ACCESS_COPY_DEST);

    // SAFETY: one unique ring slot pinned through completion. Same-size,
    // single-mip typed resources. All temporary layouts are restored.
    unsafe {
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
            as usize;
        let offset = convert::slot_offset(slot, step);
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr + offset;
        let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + i * step,
        };
        device.CreateShaderResourceView(color, None, at(0));
        match guide {
            Guide::Hit { .. } => device.CreateShaderResourceView(guide_image, None, at(1)),
            Guide::Scene(format) => {
                let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV {
                            MipLevels: 1,
                            ..Default::default()
                        },
                    },
                };
                device.CreateShaderResourceView(guide_image, Some(&view), at(1));
            }
        }
        device.CreateUnorderedAccessView(temp.as_ref(), None, None, at(2));
        let table = D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: heap.GetGPUDescriptorHandleForHeapStart().ptr + offset as u64,
        };
        if let Some((g, p)) = check {
            g.begin(list, p);
        }
        barriers::record_textures(&list.list, &[write]);
        list.list.SetDescriptorHeaps(&[Some(heap.clone())]);
        list.list.SetComputeRootSignature(&pass.root);
        list.list.SetPipelineState(&pass.pso);
        list.list.SetComputeRootDescriptorTable(0, table);
        if let Some(c) = &counter {
            list.list
                .SetComputeRootUnorderedAccessView(1, c.buffer.GetGPUVirtualAddress());
        }
        list.list
            .Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        barriers::record_textures(&list.list, &[read]);
        barriers::record_textures(&list.list, &[to_src, to_dst]);
        list.list.CopyResource(color, temp.as_ref());
        barriers::record_textures(&list.list, &[from_src, from_dst]);
        if let Some((g, _)) = check {
            g.end(list);
        }
        if let Some(c) = counter {
            barriers::buffer_wait(
                list,
                &c.buffer,
                [barriers::SYNC_COMPUTE_SHADING, barriers::SYNC_COPY],
                [
                    barriers::ACCESS_UNORDERED_ACCESS,
                    barriers::ACCESS_COPY_SOURCE,
                ],
            );
            crate::lighting_probe::filter_stats(list, &c.buffer);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nonempty_spatial_and_same_list_resolve_qualify() {
        assert_eq!(
            Work::Direct([1; 3]).role("ff6fdf23ce0b9048", false),
            Some(Role::Spatial)
        );
        let spatial = "63381c3250b287fa";
        let resolve = "71883e40620a567a";
        for groups in [[0, 1, 1], [1, 0, 1], [1, 1, 0]] {
            assert_eq!(Work::Direct(groups).role(spatial, false), None);
            assert_eq!(Work::Direct(groups).role(resolve, true), None);
        }
        let groups = [30, 17, 1];
        assert_eq!(
            Work::Direct(groups).role(spatial, false),
            Some(Role::Spatial)
        );
        assert_eq!(
            Work::Direct(groups).role(resolve, true),
            Some(Role::Resolve)
        );
        assert_eq!(Work::Direct(groups).role(resolve, false), None);
        assert_eq!(
            Work::Direct(groups).role("ff6fdf23ce0b9048", true),
            Some(Role::Spatial)
        );
        assert_eq!(Work::Direct(groups).role("other", true), None);
    }

    #[test]
    fn guide_addresses_follow_the_producer_grid() {
        let grid = [1968, 1104];
        assert_eq!(super::guide_shift(grid, grid), Some(0));
        assert_eq!(super::guide_shift(grid, [984, 552]), Some(1));
        assert_eq!(super::guide_shift([9, 7], [5, 4]), Some(1));
        assert_eq!(super::guide_shift(grid, [984, 1104]), None);
        assert_eq!(super::guide_shift(grid, [0, 0]), None);
    }
    #[test]
    fn reflection_programs_compile() {
        for shift in [0, 1] {
            for signed in [false, true] {
                for stats in [false, true] {
                    crate::host::compile(
                        &filter_source(signed, stats, shift),
                        windows::core::s!("main"),
                        windows::core::s!("cs_5_1"),
                    )
                    .unwrap();
                }
            }
        }
        for source in [CHECK, include_str!("reflection.hlsl"), DESPECKLE] {
            crate::host::compile(
                source,
                windows::core::s!("main"),
                windows::core::s!("cs_5_1"),
            )
            .unwrap();
        }
    }
    #[test]
    fn final_light_uses_depth_views_and_rejects_stencil_and_colour() {
        assert_eq!(
            depth_format(DXGI_FORMAT_R32G8X24_TYPELESS),
            Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS)
        );
        assert_eq!(
            depth_format(DXGI_FORMAT_R24G8_TYPELESS),
            Some(DXGI_FORMAT_R24_UNORM_X8_TYPELESS)
        );
        assert_eq!(
            depth_format(DXGI_FORMAT_R32_TYPELESS),
            Some(DXGI_FORMAT_R32_FLOAT)
        );
        assert_eq!(depth_format(DXGI_FORMAT_X32_TYPELESS_G8X24_UINT), None);
        assert_eq!(depth_format(PACKED), None);
    }

    #[test]
    fn rejects_wrong_size_format_and_multisampling() {
        let mut d = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 17,
            Height: 9,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: COLOR,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        assert!(eligible(&d, [17, 9], COLOR));
        assert!(!eligible(&d, [16, 9], COLOR));
        assert!(!eligible(&d, [17, 9], HIT));
        d.SampleDesc.Count = 2;
        assert!(!eligible(&d, [17, 9], COLOR));
    }
}
