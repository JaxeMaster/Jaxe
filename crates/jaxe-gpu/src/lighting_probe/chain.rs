//! Opt-in trace of the screen probe passes. Status is recorded at command
//! recording time. Readbacks are tagged separately at submission.
use super::*;

pub(crate) fn chain_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_PROBE_CHAIN").as_deref() == Ok("1")) && enabled()
}

fn event(key: String, warning: bool) {
    let frame = crate::queue::presented() + 1;
    let first = history(|h| {
        let n = h
            .frames
            .entry(frame)
            .or_default()
            .chain
            .entry(key.clone())
            .or_default();
        *n += 1;
        *n == 1
    });
    if warning && first {
        tracing::warn!(
            frame,
            key,
            "AMD probe chain: incomplete dispatch or RT binding"
        );
    }
}

pub(crate) fn ray_status(hash: &str, view: Option<u32>, state: &str) {
    if hash == "f22a76fcb967ee59" && chain_enabled() {
        event(format!("{hash}_view{view:?}_{state}"), state != "built");
    }
}
pub(crate) fn dispatch_status(hash: &str, role: &str, bound: bool) {
    if chain_enabled() {
        event(
            format!("{role}_{hash}_{}", if bound { "bound" } else { "dropped" }),
            !bound,
        );
    }
}

// Descriptor words are in D3D12 layout. An SRV starts at MostDetailedMip,
// a UAV at MipSlice. The resource default view starts at zero.
pub(super) fn view_mip(words: Option<&[u32; 10]>, out: bool) -> u32 {
    words.map_or(0, |d| d[if out { 2 } else { 4 }])
}

pub(super) struct Buffer {
    pub(super) source: ID3D12Resource,
    pub(super) offset: u64,
    pub(super) bytes: u64,
    pub(super) stride: usize,
    pub(super) key: String,
}

impl Buffer {
    pub(super) fn args(source: &ID3D12Resource, offset: u64, tag: &str) -> Self {
        Self {
            source: source.clone(),
            offset,
            bytes: 12,
            stride: 4,
            key: format!("probe_args_{tag}"),
        }
    }
}

pub(super) fn rejected(hash: &str, reason: &'static str) {
    *lock(&REJECTIONS)
        .entry((hash.to_owned(), reason))
        .or_default() += 1;
    MISSED.fetch_add(1, Relaxed);
}

// A single monotonically increasing ID separates repeated dispatches. It
// describes recording order only. The submission markers establish list order.
pub(super) fn dispatch_id() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    SEQ.fetch_add(1, Relaxed)
}

pub(super) fn buffers(
    list: &HostList,
    hash: &str,
    role: Option<&str>,
    bindings: &[Named],
    id: u64,
) -> Vec<Buffer> {
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut tracked = Vec::new();
    for n in bindings {
        let out = matches!(n.view, View::Unordered(..) | View::Placed(true, ..));
        let trace_records = role == Some("probe_trace") && out && (n.slot, n.entry) == (1, 11);
        let trace_aux = hash == "f22a76fcb967ee59" && out && (n.slot, n.entry) == (1, 12);
        let inject_records = hash == "6bb493a39685ddcc" && !out && (n.slot, n.entry) == (1, 3);
        let age = role == Some("probe_gather") && (n.slot, n.entry) == (0, 46);
        let gather_cb = role == Some("probe_gather") && (n.slot, n.entry) == (1, 18);
        let temporal_cb = role == Some("probe_temporal") && (n.slot, n.entry) == (1, 28);
        let exposure = role == Some("probe_temporal") && n.slot == 0 && matches!(n.entry, 23 | 38);
        let probe = match role {
            Some("probe_trace") => trace_records || trace_aux,
            Some("probe_irradiance") => n.slot == 1 && matches!(n.entry, 0 | 2 | 5 | 6),
            Some("probe_filter") => n.slot == 1,
            Some("probe_inject" | "probe_response") => true,
            Some("tile_lights" | "pass_buffer") => out,
            _ => age || gather_cb || temporal_cb || exposure,
        };
        if !probe && !(out && trace::watching()) {
            continue;
        }
        let binding = if let View::Constant(a, n) = n.view {
            if !(gather_cb || temporal_cb) {
                continue;
            }
            crate::shadow::found(a, u64::from(n)).map(|s| (s, a, u64::from(n)))
        } else {
            crate::descriptor::host::buffer_copy(&n.view)
        };
        let Some((shadow, address, len)) = binding else {
            if probe && n.view.is_buffer() && (out || n.slot == 1 || exposure || age) {
                rejected(hash, "unresolved buffer");
            }
            continue;
        };
        // Match both guest address and actual GPU allocation. Distinct views
        // may alias, and a resource may be remapped at the same guest address.
        if shadow.offset_in(address).is_none() {
            if probe {
                rejected(hash, "invalid buffer offset");
            }
            continue;
        }
        let gpu = shadow.gpu(address);
        let windows = if out {
            trace::windows(address, gpu, len)
        } else {
            Vec::new()
        };
        let watched = !windows.is_empty();
        if !probe && !watched {
            continue;
        }
        let source = shadow.buffer.clone();
        let (base, width) = unsafe { (source.GetGPUVirtualAddress(), source.GetDesc().Width) };
        let Some(offset) = gpu.checked_sub(base) else {
            rejected(hash, "invalid GPU address");
            continue;
        };
        let bytes = len
            .min(shadow.left(address))
            .min(width.saturating_sub(offset));
        // The producer and consumer must sample the same record indices.
        let records = trace_records || (inject_records && bytes.is_multiple_of(12));
        let stride = if records { 12 } else { 4 };
        if bytes < stride {
            rejected(hash, "short buffer");
            continue;
        }
        // Observe both work lists and the count table at consumption only.
        // Watching their full ranges also copied every aliased declaration
        // (60 extra readbacks per frame). Keep the two 12-byte ExecuteIndirect
        // watches from draw.rs, including writers we haven't seen before.
        if age
            || (n.slot == 1
                && matches!(
                    (role, n.entry),
                    (Some("probe_inject"), 11) | (Some("probe_response"), 1 | 2)
                ))
        {
            trace::watch(address, shadow.id(), gpu, bytes);
        }
        if watched {
            trace::write(list, "uav_overlap", address, bytes, Some(&shadow));
        }
        // Preserve the full declared binding for known passes. Independently
        // fingerprint the small overlap even in a very large aliased UAV.
        for (off, nbytes) in windows {
            let nbytes = nbytes.min(bytes.saturating_sub(off));
            if nbytes < 4 || (probe && off == 0 && nbytes == bytes) {
                continue;
            }
            let start = offset + off;
            tracked.push(Buffer{source:source.clone(), offset:start, bytes:nbytes,stride:4,
                 key:format!("probe_writer_{hash}_dispatch{id}_t{}+{}_buf{}_off{start}_len{nbytes}_word_nonzero_out",n.slot,n.entry,shadow.id())});
        }
        let Some(name) = role.filter(|_| probe) else {
            continue;
        };
        let tag = if matches!(
            name,
            "probe_response" | "probe_writer" | "probe_inject" | "probe_filter" | "probe_irradiance"
        ) {
            format!("_dispatch{id}")
        } else {
            String::new()
        };
        let mut key = format!(
            "{name}_{hash}{tag}_t{}+{}_buf{}_off{offset}_len{bytes}",
            n.slot,
            n.entry,
            shadow.id()
        );
        if gather_cb || temporal_cb {
            key.push_str("_constants");
        } else if exposure {
            key.push_str("_exposure");
        } else {
            key.push_str(if records {
                "_record_nonzero"
            } else {
                "_word_nonzero"
            });
        }
        key.push_str(if out { "_out" } else { "_in" });
        let b = Buffer {
            source,
            offset,
            bytes,
            stride: stride as usize,
            key,
        };
        if out {
            if records || trace_aux
                || (!watched
                    && !matches!(
                        role,
                        Some("probe_response" | "tile_lights" | "probe_inject" | "probe_filter" | "probe_irradiance")
                    ))
            {
                after.push(b);
            } else {
                tracked.push(b);
            }
        } else if before.len() < 12 || n.slot == 1 {
            before.push(b);
        } else {
            rejected(hash, "buffer input limit");
        }
    }
    // Never let an ordinary texture output suppress buffer observations.
    before.extend(tracked.iter().map(|b| Buffer {
        source: b.source.clone(),
        offset: b.offset,
        bytes: b.bytes,
        stride: b.stride,
        key: format!("{}_before", b.key.trim_end_matches("_out")),
    }));
    after.extend(tracked);
    if role == Some("probe_trace") && after.is_empty() {
        event("trace_records_unavailable".into(), false);
    }
    if role != Some("pass_buffer")
        && let Some([a, b]) = stats::samples(hash, id)
    {
        before.push(a);
        after.push(b);
    }
    copy_buffers(list, before);
    after
}

// Four bounded strips. Align each start to a whole packed ray record.
// Short views use just one copy rather than counting repeated data.
fn strips(bytes: u64, stride: usize) -> (usize, usize, usize) {
    let total = bytes / stride as u64;
    let rows = if total >= 256 { 4 } else { 1 };
    let width = (total / rows).min(256) as usize;
    (rows as usize, width, width * stride)
}

pub(super) fn copy_buffers(list: &HostList, buffers: Vec<Buffer>) {
    let mut waited = false;
    for b in buffers {
        let (rows, width, size) = if b.stride == 4 && b.bytes <= ROW as u64 {
            // Include the complete responsiveness allocation and short constants.
            if b.bytes >= 1024 && b.bytes.is_multiple_of(16) && !b.key.ends_with("_constants_in") {
                (4, b.bytes as usize / 16, b.bytes as usize / 4)
            } else {
                (1, b.bytes as usize / 4, b.bytes as usize / 4 * 4)
            }
        } else {
            strips(b.bytes, b.stride)
        };
        if width == 0 {
            continue;
        }
        let Some(buffer) = acquire_trace(&b.key) else {
            MISSED.fetch_add(1, Relaxed);
            continue;
        };
        if !waited {
            crate::barriers::wait(list, crate::barriers::Wait::CopyBefore);
            waited = true;
        }
        list.keep(&b.source);
        for row in 0..rows {
            let at = (b.bytes / b.stride as u64 / rows as u64) * row as u64 * b.stride as u64;
            // SAFETY: both resources are retained through list reset. Each strip fits
            // inside its slice of the checked source extent and its readback row.
            unsafe {
                list.list.CopyBufferRegion(
                    &buffer,
                    (row * ROW) as u64,
                    &b.source,
                    b.offset + at,
                    size as u64,
                );
            }
        }
        list.lighting_probe(Probe(Some(Sample {
            region: None,
            buffer,
            frame: 0,
            name: b.key,
            format: 0,
            width,
            rows,
            depth: 1,
            bpp: b.stride,
            motion: None,
        })));
    }
    if waited {
        crate::barriers::wait(list, crate::barriers::Wait::CopyAfter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn views_select_their_own_mip() {
        let mut words = [0; 10];
        words[2] = 3;
        words[4] = 1;
        assert_eq!(view_mip(Some(&words), true), 3);
        assert_eq!(view_mip(Some(&words), false), 1);
        assert_eq!(view_mip(None, true), 0);
    }
    #[test]
    fn samples_stay_in_view() {
        for bytes in [
            0,
            3,
            4,
            11,
            12,
            255,
            3069,
            3072,
            65536,
            1884160,
            u32::MAX as u64,
        ] {
            for stride in [4, 12] {
                let (rows, width, size) = strips(bytes, stride);
                assert!(rows <= 4 && size <= ROW && size == width * stride);
                assert!(size as u64 * rows as u64 <= bytes);
            }
        }
        assert_eq!(decode("", 0, &[0; 12], None), 0.);
        let mut record = [0; 12];
        record[11] = 1;
        assert_eq!(decode("", 0, &record, None), 1.);
    }
}
