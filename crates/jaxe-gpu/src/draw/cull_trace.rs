use super::*;
use crate::hostmem::Pool;
use std::sync::OnceLock;

const N: u64 = 1 << 20;
const SIZE: u64 = 32;
const SAMPLES: u64 = 8192;
const SAMPLE_BYTES: u64 = 800 + 2048;
const SAMPLE_BASE: u64 = N * SIZE;
struct Trace {
    samples: AtomicU64,
    dst: ID3D12Resource,
    tags: ID3D12Resource,
    ptr: usize,
    next: AtomicU64,
    path: std::path::PathBuf,
    pending: std::sync::Mutex<Vec<(u64, u64)>>,
}
static TRACE: OnceLock<Option<Trace>> = OnceLock::new();

pub(super) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("JAXE_CULL_TRACE").is_some())
}

fn init(path: std::path::PathBuf) -> Option<Trace> {
    let host = crate::host::host()?;
    let dst = host.read_back_buffer(Pool::Diagnostics, SAMPLE_BASE + SAMPLES * SAMPLE_BYTES)?;
    let (tags, data) = host.upload_buffer(Pool::Diagnostics, N * 4)?;
    let mut ptr = std::ptr::null_mut();
    // SAFETY: fresh upload mapping, initialized before any GPU reads.
    // Keep both resources and the readback mapping for the process lifetime.
    unsafe {
        for i in 0..N {
            data.add(i as usize * 4)
                .cast::<u32>()
                .write_unaligned(0xc0110000 ^ i as u32);
        }
        dst.Map(0, None, Some(&mut ptr)).ok()?;
    }
    tracing::info!(?path, "cull trace armed");
    Some(Trace {
        pending: Default::default(),
        samples: AtomicU64::new(0),
        dst,
        tags,
        ptr: ptr as usize,
        next: AtomicU64::new(0),
        path,
    })
}

#[derive(Default)]
pub(super) struct Inputs<'a> {
    pub table: Option<(&'a ID3D12Resource, u64)>,
    pub first_group: Option<u32>,
    pub offsets: [Option<u64>; 2],
}

pub(super) fn record<'a>(
    list: &HostList,
    src: &ID3D12Resource,
    at: u64,
    count: Option<(&ID3D12Resource, u64)>,
    heap: Option<&crate::descriptor::host::HostHeap>,
    slot: Option<u32>,
    pipeline: &HostPipeline,
    sent: &Sent,
    inputs: impl FnOnce(u64) -> Option<Inputs<'a>>,
) -> Option<(u64, Option<(u64, u32)>)> {
    let t = TRACE
        .get_or_init(|| {
            let path = std::env::var_os("JAXE_CULL_TRACE")?;
            let t = init(path.into());
            if t.is_none() {
                tracing::error!("cull trace allocation failed");
            }
            t
        })
        .as_ref()?;
    let id = t.next.fetch_add(1, Ordering::Relaxed);
    if id >= N {
        if id == N {
            tracing::warn!("cull trace full");
        }
        return None;
    }
    let off = id * SIZE;
    let mut sample = None;
    let input = inputs(id);
    // SAFETY: the indirect execution holds its validated source ranges.
    // One unique destination per recording. Order copies before the tag,
    // and the tag before ExecuteIndirect. No changes to dispatch counts.
    unsafe {
        let l = &list.list;
        crate::barriers::sync_wait(list);
        list.note_gpu_work();
        l.CopyBufferRegion(&t.dst, off, src, at, 12);
        // Only copy validated subranges of the already-bound argument
        // resource and the verified live scratch chunk. No refresh or rebind.
        if let Some(input) = input {
            let n = t.samples.fetch_add(1, Ordering::Relaxed);
            if n < SAMPLES {
                let base = SAMPLE_BASE + n * SAMPLE_BYTES;
                let mut mask = 0;
                if let Some((buf, pos)) = input.table
                    && pos + 20 <= buf.GetDesc().Width
                {
                    list.keep(buf);
                    l.CopyBufferRegion(&t.dst, base, buf, pos, 20);
                    mask |= 1;
                }
                for (i, (dest, len)) in [(32, 288), (320, 456)].into_iter().enumerate() {
                    if let Some(pos) = input.offsets[i]
                        && pos
                            .checked_add(len)
                            .is_some_and(|end| end <= src.GetDesc().Width)
                    {
                        l.CopyBufferRegion(&t.dst, base + dest, src, pos, len);
                        mask |= 2 << i;
                    }
                }
                if mask & 4 != 0
                    && count.is_none()
                    && let (Some(first), Some(header)) = (input.first_group, input.offsets[1])
                    && src.GetDesc().Width >= 0xae00000
                    && at <= 0xae00000 - 12
                    && header <= 0xae00000 - 456
                    && (at | header) & 3 == 0
                    && let Some((root, pso)) = crate::indirect::group_probe()
                    && let Some((out, offset)) = list.indirect_slot(2048)
                {
                    list.keep(&out);
                    let source = src.GetGPUVirtualAddress();
                    let dest = out.GetGPUVirtualAddress() + offset;
                    let params = [at as u32, header as u32, 0xae00000, first, 0, 0];
                    crate::barriers::sync_wait(list);
                    l.SetComputeRootSignature(root);
                    l.SetPipelineState(pso);
                    l.SetComputeRoot32BitConstants(0, 6, params.as_ptr().cast(), 0);
                    l.SetComputeRootShaderResourceView(1, source);
                    l.SetComputeRootShaderResourceView(2, source);
                    l.SetComputeRootUnorderedAccessView(3, dest);
                    l.SetComputeRootUnorderedAccessView(4, dest);
                    l.Dispatch(1, 1, 1);
                    crate::barriers::sync_wait(list);
                    l.CopyBufferRegion(&t.dst, base + 800, &out, offset, 2048);
                    // Restore exactly the root bindings cached by the preceding bind.
                    l.SetComputeRootSignature(&pipeline.root);
                    l.SetPipelineState(&pipeline.pso);
                    for (k, h) in sent.had[1].iter().enumerate() {
                        let k = k as u32;
                        match h.kind {
                            x if x == Arg::Constants as u8 => l.SetComputeRoot32BitConstants(
                                k,
                                h.words.len() as u32,
                                h.words.as_ptr().cast(),
                                0,
                            ),
                            x if x == Arg::Srv as u8 => {
                                l.SetComputeRootShaderResourceView(k, h.value)
                            }
                            x if x == Arg::Uav as u8 => {
                                l.SetComputeRootUnorderedAccessView(k, h.value)
                            }
                            x if x == Arg::Cbv as u8 => {
                                l.SetComputeRootConstantBufferView(k, h.value)
                            }
                            x if x == Arg::Table as u8 => l.SetComputeRootDescriptorTable(
                                k,
                                D3D12_GPU_DESCRIPTOR_HANDLE { ptr: h.value },
                            ),
                            _ => {}
                        }
                    }
                    mask |= 8;
                }
                if mask & 8 != 0 {
                    t.pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((id, n));
                }
                sample = Some((n, mask));
            } else if n == SAMPLES {
                tracing::warn!("cull input samples full");
            }
        }
        if let Some((buf, pos)) = count {
            l.CopyBufferRegion(&t.dst, off + 12, buf, pos, 4);
        }
        if let (Some(h), Some(i)) = (heap, slot) {
            for (b, pos) in [(h.strides_buffer(), 16), (h.shifts_buffer(), 20)] {
                if let Some(b) = b {
                    let from = u64::from(i) * 4;
                    if from + 4 <= b.GetDesc().Width {
                        list.keep(b);
                        l.CopyBufferRegion(&t.dst, off + pos, b, from, 4);
                    }
                }
            }
        }
        crate::barriers::sync_wait(list);
        l.CopyBufferRegion(&t.dst, off + 28, &t.tags, id * 4, 4);
        crate::barriers::sync_wait(list);
    }
    Some((id, sample))
}

// Word 6 is written only after ExecuteIndirect and a full GPU barrier.
pub(super) fn after(list: &HostList, id: u64) {
    let Some(Some(t)) = TRACE.get() else { return };
    crate::barriers::sync_wait(list);
    list.note_gpu_work();
    unsafe {
        list.list
            .CopyBufferRegion(&t.dst, id * SIZE + 24, &t.tags, id * 4, 4);
    }
    if id == 0 || id % 128 != 0 {
        return;
    }
    let mut pending = t.pending.lock().unwrap_or_else(|e| e.into_inner());
    pending.retain(|&(prior, n)| {
        let mut row = [0u8; 32];
        if !crate::host::read_title((t.ptr + (prior * SIZE) as usize) as *const u8, &mut row) {
            return true;
        }
        let tag = (0xc0110000u32 ^ prior as u32).to_le_bytes();
        if row[24..28] != tag || row[28..32] != tag {
            return true;
        }
        let mut groups = [0u8; 2048];
        if !crate::host::read_title(
            (t.ptr + (SAMPLE_BASE + n * SAMPLE_BYTES + 800) as usize) as *const u8,
            &mut groups,
        ) {
            return true;
        }
        let valid = groups
            .chunks_exact(32)
            .filter(|r| r[..4] == 2u32.to_le_bytes());
        let mut records = 0;
        let mut markers = 0;
        for g in valid {
            records += 1;
            markers += g[8..].chunks_exact(4).filter(|w| *w == b"vVIE").count();
        }
        tracing::info!(
            trace_id = prior,
            records,
            descriptor_markers = markers,
            "GPU passed BatchCullMeshlets"
        );
        false
    });
}

pub(crate) fn dump() {
    let Some(Some(t)) = TRACE.get() else { return };
    let n = t.next.load(Ordering::Relaxed).min(N);
    let mut bytes = vec![0; (n * SIZE) as usize];
    if !crate::host::read_title(t.ptr as *const u8, &mut bytes) {
        tracing::error!("cull trace mapping unavailable");
        return;
    }
    let samples = t.samples.load(Ordering::Relaxed).min(SAMPLES);
    if samples != 0 {
        let mut data = vec![0; (samples * SAMPLE_BYTES) as usize];
        let path = t.path.with_extension("inputs");
        if !crate::host::read_title((t.ptr + SAMPLE_BASE as usize) as *const u8, &mut data)
            || std::fs::write(&path, data).is_err()
        {
            tracing::error!("cull input dump unavailable");
        }
    }
    match std::fs::write(&t.path, bytes) {
        Ok(()) => tracing::info!(n, "cull trace saved"),
        Err(e) => tracing::error!(%e,"cull trace write failed"),
    }
}
