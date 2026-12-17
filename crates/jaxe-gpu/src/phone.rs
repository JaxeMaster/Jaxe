//! AMD phone illumination. LightMixer layout and response curve adapted from
//! RedLightDOWN/VIvidia cb0fb7cb. Keep the game's exposure and lit records.
use crate::{
    descriptor::{self, View},
    host::{HostList, host},
    reflection::convert,
};
use jaxe_shader::{ResourceType, RootType, UsedResource};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Room,
    Probes,
    Emitters,
}

pub(crate) fn identify(stage: &str, hash: &str, bytes: &[u8]) -> Option<Role> {
    if stage != "compute" {
        return None;
    }
    match hash {
        "b957ea3d24638c72" => Some(Role::Probes),
        "6a62009bc6a4146e" => Some(Role::Emitters),
        _ if bytes
            .windows(b"CS_CacheScreenSpaceRadiance".len())
            .any(|b| b == b"CS_CacheScreenSpaceRadiance") =>
        {
            Some(Role::Room)
        }
        _ => None,
    }
}

pub(crate) fn enabled(role: Role) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    jaxe_shader::emit::host_is_amd_vendor()
        && *ON.get_or_init(|| std::env::var("JAXE_PHONE_LIGHT").as_deref() != Ok("0"))
        && (role != Role::Probes || crate::rt::pool().is_none())
}

const SOURCE: &str = include_str!("phone.hlsl");
fn compile(role: Role) -> windows::core::Result<Vec<u8>> {
    let flag = match role {
        Role::Room => "SAMPLE_ROOM",
        Role::Probes => "PROBES",
        Role::Emitters => "EMITTERS",
    };
    crate::host::compile(
        &format!("#define {flag}\n{SOURCE}"),
        windows::core::s!("main"),
        windows::core::s!("cs_5_1"),
    )
}
struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}
fn build(device: &ID3D12Device, role: Role) -> windows::core::Result<Pass> {
    let code = compile(role)?;
    // SAFETY: the embedded root signature and bytecode live through PSO creation.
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
        Ok(Pass { root, pso })
    }
}

// One writer per sample. Only publish on list retirement. Readers retain
// their sample across both queues. Skip a frame if all slots are in flight.
type Sample = Arc<ID3D12Resource>;
static SAMPLES: Mutex<Vec<Sample>> = Mutex::new(Vec::new());
static LAST: Mutex<Option<Sample>> = Mutex::new(None);
struct Publish(Sample);
impl Drop for Publish {
    fn drop(&mut self) {
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.0.clone());
    }
}
fn reserve() -> Option<Sample> {
    let mut pool = SAMPLES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = pool.iter().find(|s| Arc::strong_count(s) == 1) {
        return Some(s.clone());
    }
    if pool.len() >= 8 {
        return None;
    }
    let s = Arc::new(host()?.uav_buffer(crate::hostmem::Pool::Bind, 32)?);
    pool.push(s.clone());
    Some(s)
}
fn words<const N: usize>(table: u64, offset: u64) -> Option<[u32; N]> {
    let v = descriptor::view(table.checked_add(offset)?)?;
    let (a, n) = match v {
        View::Constant(a, n) => (a, u64::from(n)),
        _ => descriptor::host::buffer_range(&v)?,
    };
    let mut bytes = [0u8; 20];
    if N > 5 || n < (N * 4) as u64 || !crate::host::read_title(a as *const u8, &mut bytes[..N * 4])
    {
        return None;
    }
    Some(std::array::from_fn(|i| {
        u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
    }))
}
fn gpu(list: &HostList, table: u64, word: u32, write: bool, stride: u32) -> Option<(u64, u32)> {
    let v = descriptor::view(table.checked_add(u64::from(word) * 4)?)?;
    let d: &[u32] = match &v {
        View::Shader(_, Some(d)) if !write => d,
        View::Unordered(_, 0, Some(d)) if write => d,
        View::Placed(u, r, d) if *u == write && r[0] == 1 => d,
        _ => return None,
    };
    // Structured buffer layout, or a raw SH byte buffer. Root descriptors
    // have no bounds checking. Limit every dispatch to the backing copy too.
    // D3D12_BUFFER_SRV starts at byte 16, D3D12_BUFFER_UAV at byte 8.
    let stride_word = if write { 5 } else { 7 };
    if d[1] != 1
        || !(d[stride_word] == stride || (stride == 56 && write && d[5] == 0 && d[8] & 1 != 0))
    {
        return None;
    }
    let (copy, a, n) = descriptor::host::buffer_copy(&v)?;
    copy.offset_in(a)?;
    let len = n.min(copy.left(a));
    let va = copy.gpu(a);
    if va % 4 != 0 || len < u64::from(stride) {
        return None;
    }
    if write {
        // SAFETY: the shadow owns this buffer.
        let flags = unsafe { copy.buffer.GetDesc() }.Flags;
        if !flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS) {
            return None;
        }
    }
    list.hold_copy(&copy);
    Some((va, u32::try_from(len / u64::from(stride)).ok()?))
}
fn valid(cb: [u32; 5]) -> bool {
    let [p, k, lo, hi, n] = cb.map(f32::from_bits);
    [p, k, lo, hi, n].iter().all(|v| v.is_finite() && *v > 0.) && lo < hi
}
pub(crate) fn record(
    list: &HostList,
    role: Role,
    t0: Option<u64>,
    table: u64,
    used: &[UsedResource],
    probes: u32,
) -> bool {
    let ran = run(list, role, t0, table, used, probes).unwrap_or(false);
    if ran {
        static SAID: [std::sync::Once; 3] = [const { std::sync::Once::new() }; 3];
        SAID[role as usize].call_once(|| tracing::info!(?role, "AMD phone light pass recorded"));
    }
    ran
}
fn run(
    list: &HostList,
    role: Role,
    t0: Option<u64>,
    table: u64,
    used: &[UsedResource],
    probes: u32,
) -> Option<bool> {
    static PASSES: [OnceLock<Option<Pass>>; 3] = [const { OnceLock::new() }; 3];
    let device = &host()?.device;
    let pass = PASSES[role as usize]
        .get_or_init(|| {
            build(device, role)
                .inspect_err(|e| tracing::warn!(?role,error=%e,"AMD phone light unavailable"))
                .ok()
        })
        .as_ref()?;
    let has = |word, kind| {
        used.iter().any(|u| {
            u.root == RootType::Table
                && u.slot == 1
                && u.table_offset_dwords == word
                && u.kind == kind
        })
    };
    let l = &list.list;
    if role == Role::Room {
        if !has(16, ResourceType::Uav) {
            return None;
        }
        let image = crate::reflection::table_texture(table, 16, true)?;
        // SAFETY: a retained live UAV from the immediately preceding dispatch.
        let d = unsafe { image.texture.GetDesc() };
        if d.Format.0 != 26
            || d.DepthOrArraySize != 1
            || d.SampleDesc.Count != 1
            || !d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
        {
            return None;
        }
        let [pre, _, ic, _] = words::<4>(t0?, 168 * 4)?;
        if ![pre, ic]
            .map(f32::from_bits)
            .iter()
            .all(|v| v.is_finite() && *v > 0.)
        {
            return None;
        }
        let room = reserve()?;
        let (heap, slot) = convert::views_slot(list, device).ok()?;
        list.keep(&heap);
        list.keep(&image.texture);
        crate::barriers::compute_uav_wait(list);
        // SAFETY: unique ring slot and writable sample retained through completion.
        unsafe {
            let step =
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let offset = convert::slot_offset(slot, step as usize);
            let mut cpu = heap.GetCPUDescriptorHandleForHeapStart();
            cpu.ptr += offset;
            let mut handle = heap.GetGPUDescriptorHandleForHeapStart();
            handle.ptr += offset as u64;
            device.CreateUnorderedAccessView(&image.texture, None, None, cpu);
            l.SetDescriptorHeaps(&[Some(heap)]);
            l.SetComputeRootSignature(&pass.root);
            l.SetPipelineState(&pass.pso);
            l.SetComputeRoot32BitConstants(0, 2, [pre, ic].as_ptr().cast(), 0);
            l.SetComputeRootDescriptorTable(1, handle);
            l.SetComputeRootUnorderedAccessView(2, room.GetGPUVirtualAddress());
            l.Dispatch(1, 1, 1);
        }
        crate::barriers::compute_uav_wait(list);
        list.hold(Box::new(Publish(room)));
        return Some(true);
    }
    let room = LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    let mut ran = false;
    let mut apply = |count: u32, cb: [u32; 5], out: u64, desc: Option<u64>| {
        if count == 0 || count > 65535 * 64 {
            return;
        }
        crate::barriers::compute_uav_wait(list);
        // SAFETY: live root buffers, bounded by both views and host copies.
        unsafe {
            l.SetComputeRootSignature(&pass.root);
            l.SetPipelineState(&pass.pso);
            l.SetComputeRoot32BitConstant(0, count, 0);
            l.SetComputeRoot32BitConstants(0, 5, cb.as_ptr().cast(), 1);
            l.SetComputeRootShaderResourceView(1, room.GetGPUVirtualAddress());
            l.SetComputeRootUnorderedAccessView(2, out);
            if let Some(addr) = desc {
                l.SetComputeRootShaderResourceView(3, addr)
            }
            l.Dispatch(count.div_ceil(64), 1, 1);
        }
        crate::barriers::compute_uav_wait(list);
        ran = true;
    };
    if role == Role::Probes && has(24, ResourceType::Uav) {
        let (out, n) = gpu(list, table, 24, true, 56)?;
        apply(probes.min(n), [0; 5], out, None);
    } else if role == Role::Emitters {
        let counts = words::<2>(table, 96)?;
        let cb = words::<5>(table, 288)?;
        if !valid(cb) {
            return None;
        }
        for (src, dst, count) in [(16, 48, counts[0]), (32, 40, counts[1])] {
            if count != 0
                && has(src, ResourceType::Srv)
                && has(dst, ResourceType::Uav)
                && let Some((desc, a)) = gpu(list, table, src, false, 128)
                && let Some((out, b)) = gpu(list, table, dst, true, 16)
            {
                apply(count.min(a).min(b), cb, out, Some(desc));
            }
        }
    }
    if ran {
        list.hold(Box::new(room));
    }
    Some(ran)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compile_amd_phone_passes() {
        for role in [Role::Room, Role::Probes, Role::Emitters] {
            assert!(!compile(role).unwrap().is_empty());
        }
    }
    #[test]
    fn reject_unknown_layouts_and_invalid_curves() {
        assert_eq!(identify("pixel", "6a62009bc6a4146e", &[]), None);
        assert_eq!(identify("compute", "unknown", &[]), None);
        assert_eq!(
            identify("compute", "6a62009bc6a4146e", &[]),
            Some(Role::Emitters)
        );
        assert!(valid(
            [50.0, 0.36754447, 0.0002, 2.2, 2200.0].map(f32::to_bits)
        ));
        assert!(!valid([0; 5]));
        assert!(!valid([f32::NAN.to_bits(); 5]));
    }
}

#[cfg(test)]
mod hardware;
