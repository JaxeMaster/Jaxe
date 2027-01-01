//! Display fog only. The idea of using the last reconstruction pass and
//! relative depth comes from PengVIn and Darner Native #1301. The Jaxe
//! filter uses two 5-tap passes, typed UAVs and one private row buffer.
use crate::{
    barriers,
    host::{HostList, host},
    reflection::{convert, table_texture},
};
use jaxe_shader::{ResourceType, RootType, UsedResource};
use std::sync::{
    Arc, Mutex, Once, OnceLock,
    atomic::{AtomicBool, Ordering::Relaxed},
};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

static SMOOTH: AtomicBool = AtomicBool::new(false);
static LARGE: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
mod tests;

/// Used when the player leaves fog resolution on Default.
pub const fn default_fog_percent() -> u32 {
    75
}

/// Called once after the new grid was installed, before title threads start.
pub fn enable_fine_fog(percent: u32) {
    let large = needs_split(crate::dxgi::display_size(), percent);
    let smooth = std::env::var("JAXE_FOG_FILTER").as_deref() != Ok("0");
    LARGE.store(large, Relaxed);
    SMOOTH.store(smooth, Relaxed);
    tracing::info!(percent, large, smooth, "fog grid installed");
}

fn needs_split((w, h): (u32, u32), percent: u32) -> bool {
    // Conservatively allow for alignment of the render dimensions. Always
    // use the output size, even if an upscaler starts at a smaller size.
    let tiles = |n: u32| (u64::from(n).div_ceil(32) * 32 * u64::from(percent)).div_ceil(800);
    tiles(w).saturating_mul(tiles(h)) > u64::from(crate::indirect::PART)
}

pub(crate) fn large_grid() -> bool {
    LARGE.load(Relaxed)
}
pub(crate) fn enabled() -> bool {
    SMOOTH.load(Relaxed)
}

pub(crate) const FULL: &str = "d9978c76c746d809";
pub(crate) const LAST: &str = "982f3cccd5c04294";

/// Table 1 dword offsets: depth, current packed light, current transmission.
/// The classified shaders have an extra ray list. Skip the history outputs.
pub(crate) fn layout(hash: &str) -> Option<[u32; 3]> {
    match hash {
        FULL | LAST => Some([120, 176, 200]),
        "e1a4af1d3785a7ab" | "db967f7b25eba39a" => Some([112, 168, 192]),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct Pending(Option<u64>);

pub(crate) fn matches_views(hash: &str, used: &[UsedResource]) -> bool {
    let Some([depth, light, clear]) = layout(hash) else {
        return false;
    };
    let has = |word, kind| {
        used.iter().any(|u| {
            u.root == RootType::Table
                && u.slot == 1
                && u.table_offset_dwords == word
                && u.kind == kind
        })
    };
    has(depth, ResourceType::Srv) && has(light, ResourceType::Uav) && has(clear, ResourceType::Uav)
}

impl Pending {
    pub(crate) fn follows(&mut self, hash: &str, table: u64) -> bool {
        let previous = self.0.take();
        if table == 0 || layout(hash).is_none() {
            return false;
        }
        if hash == FULL {
            self.0 = Some(table);
            return false;
        }
        hash != LAST || previous == Some(table)
    }

    pub(crate) fn after(
        &mut self,
        list: &HostList,
        hash: &str,
        table: u64,
        replaced: bool,
        used: &[UsedResource],
    ) -> bool {
        if replaced || !matches_views(hash, used) {
            self.0 = None;
            return false;
        }
        if !self.follows(hash, table) {
            return false;
        }
        let Some([depth, light, clear]) = layout(hash) else {
            return false;
        };
        let (Some(d), Some(l), Some(t)) = (
            table_texture(table, depth, false),
            table_texture(table, light, true),
            table_texture(table, clear, true),
        ) else {
            return false;
        };
        let Some(h) = host() else {
            return false;
        };
        static PASS: OnceLock<Option<Pass>> = OnceLock::new();
        let Some(pass) = PASS.get_or_init(|| {
            Pass::new(&h.device)
                .inspect_err(|e| tracing::warn!(error=%e, "fog smoothing unavailable"))
                .ok()
        }) else {
            return false;
        };
        let blue = h.is_rdna4();
        if !pass.record(list, [&d.texture, &l.texture, &t.texture], blue) {
            return false;
        }
        static FIRST: Once = Once::new();
        FIRST.call_once(|| {
            // SAFETY: this resource was retained by the list.
            let desc = unsafe { l.texture.GetDesc() };
            tracing::info!(
                hash,
                width = desc.Width,
                height = desc.Height,
                blue,
                "fog smoothing recorded"
            );
        });
        true
    }
}

fn size([d, l, t]: [D3D12_RESOURCE_DESC; 3]) -> Option<[u32; 2]> {
    if [d.Format, l.Format, t.Format]
        != [
            DXGI_FORMAT_R32_FLOAT,
            DXGI_FORMAT_R32_UINT,
            DXGI_FORMAT_R10G10B10A2_UNORM,
        ]
        || d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
        || [l, t]
            .iter()
            .any(|x| !x.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS))
        || [d, l, t].iter().any(|x| {
            x.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
                || x.Width != l.Width
                || x.Height != l.Height
                || x.MipLevels != 1
                || x.DepthOrArraySize != 1
                || x.SampleDesc.Count != 1
        })
        || l.Width == 0
        || l.Height == 0
        || l.Width > 16384
        || l.Height > 16384
        || l.Width * u64::from(l.Height) > 4096 * 2304
    {
        return None;
    }
    Some([l.Width as u32, l.Height])
}

struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    scratch: Mutex<Vec<(u64, Arc<ID3D12Resource>)>>,
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
            Format: DXGI_FORMAT_R10G10B10A2_UNORM,
            ..Default::default()
        };
        // SAFETY: the feature query writes the matching structure.
        unsafe {
            device.CheckFeatureSupport(
                D3D12_FEATURE_FORMAT_SUPPORT,
                (&raw mut support).cast(),
                size_of_val(&support) as u32,
            )?;
        }
        if !support
            .Support2
            .contains(D3D12_FORMAT_SUPPORT2_UAV_TYPED_LOAD | D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE)
        {
            return Err(windows::Win32::Foundation::E_NOTIMPL.into());
        }
        let code = crate::host::compile(
            include_str!("fog.hlsl"),
            windows::core::s!("main"),
            windows::core::s!("cs_5_1"),
        )?;
        // SAFETY: root signature and bytecode remain live through creation.
        unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &code)?;
            let pso = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            })?;
            Ok(Self {
                root,
                pso,
                scratch: Mutex::default(),
            })
        }
    }

    // Only reuse a buffer once every referencing command list has retired.
    // Back off rather than grow without bound if the GPU falls behind.
    fn reserve(&self, bytes: u64) -> Option<Arc<ID3D12Resource>> {
        let mut pool = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, b)) = pool
            .iter()
            .find(|(n, b)| *n >= bytes && Arc::strong_count(b) == 1)
        {
            return Some(b.clone());
        }
        pool.retain(|(_, b)| Arc::strong_count(b) > 1);
        if pool.len() >= 4 {
            return None;
        }
        let b = Arc::new(host()?.uav_buffer(crate::hostmem::Pool::Bind, bytes)?);
        pool.push((bytes, b.clone()));
        Some(b)
    }

    fn record(&self, list: &HostList, textures: [&ID3D12Resource; 3], blue: bool) -> bool {
        // SAFETY: all three views were live at the last reconstruction.
        let Some([w, h]) = size(textures.map(|t| unsafe { t.GetDesc() })) else {
            return false;
        };
        let Some(device) = host().map(|h| &h.device) else {
            return false;
        };
        let Some(buffer) = self.reserve(u64::from(w) * u64::from(h) * 8) else {
            return false;
        };
        let Ok((heap, slot)) = convert::views_slot(list, device) else {
            return false;
        };
        list.keep(&heap);
        for tex in textures {
            list.keep(tex);
        }
        list.keep(&self.root);
        list.keep(&self.pso);
        let cmd = &list.list;
        // SAFETY: unique three-view slot. Both dispatches keep the title's
        // layouts (depth SRV, outputs UAV). Scratch covers every valid pixel.
        unsafe {
            let step = device
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
                as usize;
            let at = convert::slot_offset(slot, step);
            let mut cpu = heap.GetCPUDescriptorHandleForHeapStart();
            cpu.ptr += at;
            let mut gpu = heap.GetGPUDescriptorHandleForHeapStart();
            gpu.ptr += at as u64;
            device.CreateShaderResourceView(textures[0], None, cpu);
            for tex in &textures[1..] {
                cpu.ptr += step;
                device.CreateUnorderedAccessView(*tex, None, None, cpu);
            }
            barriers::compute_uav_wait(list);
            cmd.SetDescriptorHeaps(&[Some(heap)]);
            cmd.SetComputeRootSignature(&self.root);
            cmd.SetPipelineState(&self.pso);
            cmd.SetComputeRootDescriptorTable(1, gpu);
            cmd.SetComputeRootUnorderedAccessView(2, buffer.GetGPUVirtualAddress());
            cmd.SetComputeRoot32BitConstants(0, 4, [w, h, 0, u32::from(blue)].as_ptr().cast(), 0);
            cmd.Dispatch(w.div_ceil(8), h.div_ceil(8), 1);
            barriers::compute_uav_wait(list);
            cmd.SetComputeRoot32BitConstant(0, 1, 2);
            cmd.Dispatch(w.div_ceil(8), h.div_ceil(8), 1);
            barriers::compute_uav_wait(list);
        }
        list.hold(Box::new(buffer));
        true
    }
}
