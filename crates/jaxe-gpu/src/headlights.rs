//! Stabilize paired headlights and overhead signals after visible bloom downsampling.
//! Inspired by Qempie's Hustler investigation (see THANKS.md). Locate lamps
//! in the read-only scene input. Only the visible bloom and history are writable.
use crate::{
    barriers,
    host::{HostList, host},
    reflection::convert,
};
use std::sync::{
    Mutex, Once, OnceLock,
    atomic::{AtomicU64, Ordering},
};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

#[cfg(test)]
mod tests;

static NIGHT_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

fn night(hour: Option<i32>) -> bool {
    matches!(hour, Some(20..=23 | 0..=5))
}

fn requested() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("JAXE_STEADY_HEADLIGHTS").is_none_or(|v| v == "1"))
}

// The host device lives for the process. Recreating the upscaler must not
// restart shader compilation or wait for the worker on a recording thread.
static PREPARED: OnceLock<Pass> = OnceLock::new();

pub(crate) fn prepare() {
    static START: Once = Once::new();
    if !requested()
        || barriers::legacy::enabled()
        || !(crate::queues::hw_compute() || crate::queues::one())
    {
        return;
    }
    let Some(h) = host() else { return };
    START.call_once(|| {
        let device = h.device.clone();
        let worker = std::thread::Builder::new()
            .name("jaxe-night-glow".into())
            .spawn(move || {
                // SAFETY: the worker owns a reference to the host device.
                if unsafe { device.GetDeviceRemovedReason() }.is_err() {
                    return;
                }
                match Pass::new(&device) {
                    Ok(pass) => {
                        let _ = PREPARED.set(pass);
                        tracing::info!("headlight glow ready");
                    }
                    Err(e) => tracing::warn!(error = %e, "headlight filter unavailable"),
                }
            });
        if let Err(e) = worker {
            tracing::warn!(error = %e, "headlight preparation could not start");
        }
    });
}

/// Publish only the validated hour from the title's weather tick. Never
/// dereference title memory from the GPU submission threads.
pub fn set_headlight_hour(hour: Option<i32>) {
    if requested() {
        let frame = if night(hour) {
            crate::frame::current()
        } else {
            u64::MAX
        };
        NIGHT_FRAME.store(frame, Ordering::Relaxed);
    }
}

pub(crate) fn enabled() -> bool {
    ready_at(NIGHT_FRAME.load(Ordering::Relaxed), &PREPARED)
}

fn ready_at<T>(night_frame: u64, pass: &OnceLock<T>) -> bool {
    night_frame != u64::MAX && pass.get().is_some()
}

#[test]
fn night_glow_skips_unprepared_frames_and_stays_off_in_daylight() {
    let pass = OnceLock::new();
    assert!(!ready_at(1, &pass));
    assert!(pass.set(()).is_ok());
    assert!(ready_at(2, &pass));
    assert!(!ready_at(u64::MAX, &pass));
}

fn recent(last: u64, now: u64) -> bool {
    // Let the render thread lag the weather tick, but expire a stopped clock
    // feed (e.g. on returning to the menu).
    now.checked_sub(last).is_some_and(|age| age <= 8)
}

// Motion is a title-owned input at upscale time. Take a device-local snapshot
// while it is readable, before the title can repurpose its storage. The
// producer and consumer share the same dependency as the upscaled picture.
#[derive(Clone)]
struct Motion {
    scene: ID3D12Resource,
    data: ID3D12Resource,
    queue: usize,
    render: [u32; 2],
    pitch: u32,
    scale: [f32; 2],
    height: u32,
    fsr4: bool,
    recorded: u64,
    serial: u64,
    reset: bool,
}

#[derive(Default)]
struct Snapshots {
    slots: Vec<Motion>,
    serial: u64,
}

static SNAPSHOTS: Mutex<Snapshots> = Mutex::new(Snapshots {
    slots: Vec::new(),
    serial: 0,
});

pub(crate) fn remember(
    list: &HostList,
    scene: &ID3D12Resource,
    motion: &ID3D12Resource,
    render: [u32; 2],
    upscale: [u32; 2],
    reset: bool,
    fsr4: bool,
) {
    let now = crate::frame::current();
    let mut store = SNAPSHOTS.lock().unwrap_or_else(|e| e.into_inner());
    store.serial = store.serial.wrapping_add(1);
    // SAFETY: these views were just used by the successful FSR dispatch.
    let [v, s] = unsafe { [motion.GetDesc(), scene.GetDesc()] };
    let [x, y] = render;
    if !recent(NIGHT_FRAME.load(Ordering::Relaxed), now)
        || barriers::legacy::enabled()
        || !(crate::queues::hw_compute() || crate::queues::one())
        || v.Format != DXGI_FORMAT_R16G16_FLOAT
        || v.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || v.SampleDesc.Count != 1
        || v.DepthOrArraySize != 1
        || v.Width < u64::from(x)
        || v.Height < y
        || x < 8
        || y < 8
        || x > 4096
        || y > 2304
        || x > upscale[0]
        || y > upscale[1]
        || s.Width != u64::from(upscale[0])
        || s.Height != upscale[1]
        || upscale[0] > 8192
        || upscale[1] > 4608
    {
        return;
    }
    let pitch = (x * 4).next_multiple_of(256);
    let bytes = u64::from(pitch) * u64::from(y);
    // FSR and bloom lists may be recorded out of order. Mirror the lifetime
    // of each FSR output on the same GPU queue. A recording-time "take"
    // misses the frame whenever the bloom worker gets there first.
    let serial = store.serial;
    store.slots.retain(|v| now.saturating_sub(v.recorded) <= 8);
    let pos = store.slots.iter().position(|v| v.scene == *scene);
    let data = if let Some(i) = pos {
        let v = store.slots.swap_remove(i);
        if v.queue == list.kind && v.render == render && v.height == upscale[1] {
            barriers::buffer_wait(
                list,
                &v.data,
                [barriers::SYNC_COMPUTE_SHADING, barriers::SYNC_COPY],
                [barriers::ACCESS_SHADER_RESOURCE, barriers::ACCESS_COPY_DEST],
            );
            v.data
        } else {
            let Some(b) = host().and_then(|h| h.uav_buffer(crate::hostmem::Pool::Bind, bytes))
            else {
                return;
            };
            b
        }
    } else {
        if store.slots.len() >= 4 {
            return;
        }
        let Some(b) = host().and_then(|h| h.uav_buffer(crate::hostmem::Pool::Bind, bytes)) else {
            return;
        };
        b
    };
    list.keep(motion);
    list.keep(&data);
    list.note_gpu_work();
    let area = D3D12_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: x,
        bottom: y,
        back: 1,
    };
    crate::lighting_probe::copy_region(&list.list, motion, &data, v.Format, 0, area, 0, pitch);
    barriers::buffer_wait(
        list,
        &data,
        [barriers::SYNC_COPY, barriers::SYNC_COMPUTE_SHADING],
        [barriers::ACCESS_COPY_DEST, barriers::ACCESS_SHADER_RESOURCE],
    );
    store.slots.push(Motion {
        queue: list.kind,
        scene: scene.clone(),
        data,
        render,
        pitch,
        scale: [x as f32 / upscale[0] as f32, y as f32 / upscale[1] as f32],
        height: upscale[1],
        fsr4,
        recorded: now,
        serial,
        reset,
    });
}

pub(crate) fn after(
    list: &HostList,
    input: &ID3D12Resource,
    output: &ID3D12Resource,
    d: D3D12_RESOURCE_DESC,
) -> bool {
    let now = crate::frame::current();
    if !recent(NIGHT_FRAME.load(Ordering::Relaxed), now) {
        return false;
    }
    let vectors = {
        let store = SNAPSHOTS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(v) = store.slots.iter().find(|v| {
            v.scene == *input && v.queue == list.kind && now.saturating_sub(v.recorded) <= 1
        }) else {
            static SKIP: Once = Once::new();
            SKIP.call_once(|| {
                tracing::info!(
                    queue = list.kind,
                    "headlight filter skipped unmatched motion"
                )
            });
            return false;
        };
        v.clone()
    };
    let Some(pass) = PREPARED.get() else {
        return false;
    };
    if !pass.record(list, input, output, d, &vectors) {
        return false;
    }
    static FIRST: Once = Once::new();
    FIRST.call_once(||tracing::info!(width=d.Width,height=d.Height,render=?vectors.render,fsr4=vectors.fsr4,"motion-tracked headlight glow active"));
    true
}

fn continuous(last: (u64, u64), next: (u64, u64)) -> bool {
    next.0.checked_sub(last.0).is_some_and(|gap| gap <= 2)
        && next.1.checked_sub(last.1).is_some_and(|gap| gap <= 2)
}

struct Grid {
    size: [u32; 2],
    format: DXGI_FORMAT,
    data: ID3D12Resource,
    last: Option<(u64, u64, [u32; 2], bool)>,
}

struct Pass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    // Adjacent uses of each history must execute on a single queue. Skip
    // configurations where both queues have indistinguishable list kinds.
    grids: [Mutex<Option<Grid>>; 2],
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        let code = crate::host::compile(
            include_str!("headlights.hlsl"),
            windows::core::s!("main"),
            windows::core::s!("cs_5_1"),
        )?;
        // SAFETY: the embedded root signature and shader live through PSO creation.
        unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &code)?;
            let pipeline =
                device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                })?;
            Ok(Self {
                root,
                pipeline,
                grids: Default::default(),
            })
        }
    }

    fn record(
        &self,
        list: &HostList,
        scene: &ID3D12Resource,
        texture: &ID3D12Resource,
        d: D3D12_RESOURCE_DESC,
        vectors: &Motion,
    ) -> bool {
        let Some(h) = host() else { return false };
        let device = &h.device;
        let size = [d.Width as u32, d.Height];
        let [cols, rows] = size.map(|n| n.div_ceil(4));
        let slot = match list.kind {
            crate::allocators::DIRECT => &self.grids[0],
            crate::allocators::COMPUTE => &self.grids[1],
            _ => return false,
        };
        let mut history = slot.lock().unwrap_or_else(|e| e.into_inner());
        if history
            .as_ref()
            .is_none_or(|g| g.size != size || g.format != d.Format)
        {
            let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
                Format: d.Format,
                ..Default::default()
            };
            // SAFETY: matching writable structure.
            if unsafe {
                device.CheckFeatureSupport(
                    D3D12_FEATURE_FORMAT_SUPPORT,
                    (&raw mut support).cast(),
                    size_of_val(&support) as u32,
                )
            }
            .is_err()
                || !support.Support2.contains(
                    D3D12_FORMAT_SUPPORT2_UAV_TYPED_LOAD | D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE,
                )
            {
                return false;
            }
            let Some(data) = h.uav_buffer(
                crate::hostmem::Pool::Bind,
                u64::from(cols) * u64::from(rows) * 3 * 16,
            ) else {
                return false;
            };
            *history = Some(Grid {
                size,
                format: d.Format,
                data,
                last: None,
            });
        }
        let Some(grid) = history.as_mut() else {
            return false;
        };
        let now = crate::frame::current();
        // The FSR and bloom workers cross a frame boundary in either order.
        // A repeated serial followed by a step of two is valid on this queue.
        let reset = vectors.reset
            || !grid.last.is_some_and(|(serial, frame, render, fsr4)| {
                fsr4 == vectors.fsr4
                    && render == vectors.render
                    && continuous((serial, frame), (vectors.serial, now))
            });
        let Ok((heap, index)) = convert::views_slot(list, device) else {
            return false;
        };
        list.keep(&heap);
        list.keep(scene);
        list.keep(texture);
        list.keep(&grid.data);
        list.keep(&vectors.data);
        list.keep(&self.root);
        list.keep(&self.pipeline);
        let cmd = &list.list;
        // SAFETY: table_texture verified mip zero. The list retains the
        // descriptor slot (three views), PSO, buffer and textures until retirement.
        // Scene stays in the native dispatch's read state. Same-queue UAV
        // barriers serialize all accesses to the output and history.
        unsafe {
            let step =
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let offset = convert::slot_offset(index, step as usize);
            let mut cpu = heap.GetCPUDescriptorHandleForHeapStart();
            let mut gpu = heap.GetGPUDescriptorHandleForHeapStart();
            cpu.ptr += offset;
            gpu.ptr += offset as u64;
            device.CreateUnorderedAccessView(texture, None::<&ID3D12Resource>, None, cpu);
            cpu.ptr += step as usize;
            device.CreateShaderResourceView(scene, None, cpu);
            cmd.SetDescriptorHeaps(&[Some(heap)]);
            cmd.SetComputeRootSignature(&self.root);
            cmd.SetPipelineState(&self.pipeline);
            cmd.SetComputeRootDescriptorTable(1, gpu);
            cmd.SetComputeRootUnorderedAccessView(2, grid.data.GetGPUVirtualAddress());
            cmd.SetComputeRootShaderResourceView(3, vectors.data.GetGPUVirtualAddress());
            for phase in 0..3 {
                barriers::compute_uav_wait(list);
                let constants = [
                    size[0],
                    size[1],
                    phase,
                    u32::from(reset),
                    vectors.render[0],
                    vectors.render[1],
                    vectors.pitch / 4,
                    // Full-frame vectors and color have the same origin.
                    0,
                    0,
                    vectors.scale[0].to_bits(),
                    vectors.scale[1].to_bits(),
                    vectors.height,
                    u32::from(vectors.fsr4),
                ];
                cmd.SetComputeRoot32BitConstants(
                    0,
                    constants.len() as u32,
                    constants.as_ptr().cast(),
                    0,
                );
                cmd.Dispatch(cols.div_ceil(8), rows.div_ceil(8), 1);
            }
            barriers::compute_uav_wait(list);
        }
        grid.last = Some((vectors.serial, now, vectors.render, vectors.fsr4));
        true
    }
}
