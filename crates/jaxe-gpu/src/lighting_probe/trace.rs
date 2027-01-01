//! Submit-order provenance for responsiveness and irradiance-cache buffers.
//! A declaration is a possible write. Only readback fingerprints establish
//! a change, and invocation counts alone cannot establish a store.
use super::*;

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_PROBE_WRITERS").as_deref() == Ok("1")) && chain_enabled()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Range {
    title: u64,
    id: u64,
    gpu: u64,
    bytes: u64,
    frame: u64,
}
fn overlaps(a: u64, n: u64, b: u64, m: u64) -> bool {
    n > 0 && m > 0 && a < b.saturating_add(m) && b < a.saturating_add(n)
}
impl Range {
    // When the real GPU address is known it is authoritative. A recycled
    // guest address can point at a different allocation in the next frame.
    fn delta(self, title: u64, gpu: Option<u64>, len: u64) -> Option<i128> {
        let (start, base) = gpu.map_or((self.title, title), |g| (self.gpu, g));
        overlaps(start, self.bytes, base, len).then_some(base as i128 - start as i128)
    }
    fn intersection(self, gpu: u64, len: u64) -> Option<(u64, u64)> {
        let delta = self.delta(0, Some(gpu), len)?;
        let off = (-delta).max(0) as u64;
        Some((off, (len - off).min(self.bytes - delta.max(0) as u64)))
    }
}
static WATCH: Mutex<Vec<Range>> = Mutex::new(Vec::new());
static ACTIVE_WATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) fn watch(title: u64, id: u64, gpu: u64, bytes: u64) {
    if !enabled() || bytes == 0 {
        return;
    }
    let frame = crate::queue::presented();
    let mut ranges = lock(&WATCH);
    ranges.retain(|r| {
        frame.saturating_sub(r.frame) <= 4 && !(r.title == title && r.id == id && r.gpu == gpu)
    });
    if ranges.len() >= 16 {
        ranges.remove(0);
    }
    ranges.push(Range {
        title,
        id,
        gpu,
        bytes,
        frame,
    });
    ACTIVE_WATCH.store(true, Relaxed);
}
pub(super) fn watching() -> bool {
    ACTIVE_WATCH.load(Relaxed) && enabled()
}
fn matching(title: u64, gpu: Option<u64>, bytes: u64) -> Option<(Range, i128)> {
    if !watching() {
        return None;
    }
    let now = crate::queue::presented();
    lock(&WATCH)
        .iter()
        .rev()
        .copied()
        .filter(|r| now.saturating_sub(r.frame) <= 4)
        .find_map(|r| r.delta(title, gpu, bytes).map(|d| (r, d)))
}
// Include every watched suballocation in a larger aliased UAV.
pub(super) fn windows(gpu: u64, bytes: u64) -> Vec<(u64, u64)> {
    if !watching() {
        return Vec::new();
    }
    let now = crate::queue::presented();
    let mut spans: Vec<_> = lock(&WATCH)
        .iter()
        .filter(|r| now.saturating_sub(r.frame) <= 4)
        .filter_map(|r| r.intersection(gpu, bytes))
        .collect();
    spans.sort_unstable();
    spans.dedup();
    spans
}
pub(crate) fn write(
    list: &HostList,
    action: &str,
    title: u64,
    bytes: u64,
    shadow: Option<&crate::shadow::Shadow>,
) {
    if !watching() {
        return;
    }
    let gpu = shadow.and_then(|s| s.offset_in(title).map(|_| s.gpu(title)));
    if let Some((r, delta)) = matching(title, gpu, bytes) {
        let id = shadow.map_or(0, |s| s.id());
        let space = if gpu.is_some() { "gpu" } else { "title" };
        list.lighting_op(format!(
            "{action}_buf{id}_watch{}_delta{delta}_len{bytes}_{space}",
            r.id
        ));
    }
}

// Only emit a post-copy observation once the command was actually recorded.
// Other deferred title writes have declarations but no immediate GPU boundary.
pub(crate) fn card_copy(
    list: &HostList,
    dest: &crate::shadow::Shadow,
    address: u64,
    bytes: u64,
    sequence: Option<u64>,
) -> Option<u64> {
    if !watching() || list.kind != crate::allocators::DIRECT {
        return None;
    }
    let regions = windows(dest.gpu(address), bytes);
    if regions.is_empty() {
        return None;
    }
    let id = sequence.unwrap_or_else(chain::dispatch_id);
    let edge = if sequence.is_none() { "before" } else { "out" };
    let start = dest.offset(address);
    list.lighting_op(format!("copy_dispatch{id}_{edge}"));
    let samples=regions.into_iter().filter(|&(_,len)|len>=4).map(|(off,len)| {
        let offset=start+off;
        chain::Buffer{source:dest.buffer.clone(),offset,bytes:len,stride:4,
           key:format!("probe_writer_copy_dispatch{id}_t0+0_buf{}_off{offset}_len{len}_word_nonzero_{edge}",dest.id())}
    }).collect();
    chain::copy_buffers(list, samples);
    Some(id)
}

pub(crate) fn submitted(
    frame: u64,
    queue: usize,
    submission: u64,
    index: usize,
    list: u64,
    ops: &[String],
) {
    if ops.is_empty() {
        return;
    }
    history(|h| {
        let seq = &mut h.frames.entry(frame).or_default().commands;
        for (i, op) in ops.iter().enumerate() {
            if seq.len() >= 256 {
                *seq.entry("overflow".to_owned()).or_default() += 1;
                continue;
            }
            let key = format!("s{submission:012}_q{queue}_i{index:05}_list{list}_op{i:04}_{op}");
            *seq.entry(key).or_default() += 1;
        }
    })
}

pub(crate) enum Work<'a> {
    Direct([u32; 3]),
    Indirect {
        source: &'a ID3D12Resource,
        at: u64,
        max: u32,
        counted: bool,
        split: bool,
        irradiance: Option<(u64, u64, Option<u32>)>,
    },
}

pub(super) struct Query {
    heap: Arc<ID3D12QueryHeap>,
    sample: Sample,
}
fn heap(irradiance: bool) -> Option<Arc<ID3D12QueryHeap>> {
    // Preserve two execution counters per frame even when other writers
    // use every ordinary query slot.
    static IRRADIANCE: Mutex<Vec<Arc<ID3D12QueryHeap>>> = Mutex::new(Vec::new());
    static HEAPS: Mutex<Vec<Arc<ID3D12QueryHeap>>> = Mutex::new(Vec::new());
    let mut pool = lock(if irradiance { &IRRADIANCE } else { &HEAPS });
    if let Some(h) = pool.iter().find(|h| Arc::strong_count(h) == 1) {
        return Some(h.clone());
    }
    if pool.len() >= (if irradiance { 12 } else { 128 }) {
        return None;
    }
    let mut heap: Option<ID3D12QueryHeap> = None;
    // SAFETY: single private slot, retained until the list is reset.
    unsafe {
        crate::host::host()?
            .device
            .CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS,
                    Count: 1,
                    NodeMask: 0,
                },
                &mut heap,
            )
            .ok()?;
    }
    let heap = Arc::new(heap?);
    pool.push(heap.clone());
    Some(heap)
}

pub(super) fn begin(list: &HostList, tag: &str, work: Work<'_>) -> Option<Query> {
    if !enabled() {
        return None;
    }
    match work {
        Work::Direct([x, y, z]) => list.lighting_op(format!("{tag}_direct_{x}x{y}x{z}")),
        Work::Indirect {
            source,
            at,
            max,
            counted,
            split,
            irradiance,
        } => {
            let mut command = format!("{tag}_indirect_max{max}_counted{counted}_split{split}");
            if let Some((id, offset, selector)) = irradiance {
                command.push_str(&format!("_argsbuf{id}_off{offset}"));
                if let Some(index) = selector {
                    command.push_str(&format!("_selector{index}"));
                }
            }
            list.lighting_op(command);
            // Capture the first bounded record, even on a split. The query
            // below counts invocations across every part of the command.
            let d = unsafe { source.GetDesc() };
            if d.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER
                && max > 0
                && at.is_multiple_of(4)
                && at.checked_add(12).is_some_and(|end| end <= d.Width)
            {
                chain::copy_buffers(list, vec![chain::Buffer::args(source, at, tag)]);
            }
        }
    }
    if list.kind != crate::allocators::DIRECT {
        list.lighting_op(format!("{tag}_invocations_unavailable_non_direct"));
        return None;
    }
    let name = format!("probe_exec_{tag}");
    let Some((heap, buffer)) =
        heap(irradiance_sample(&name)).and_then(|h| acquire_trace(&name).map(|b| (h, b)))
    else {
        MISSED.fetch_add(1, Relaxed);
        return None;
    };
    // SAFETY: exclusive heap slot, compute dispatch on a direct or compute list.
    unsafe {
        list.list
            .BeginQuery(heap.as_ref(), D3D12_QUERY_TYPE_PIPELINE_STATISTICS, 0);
    }
    Some(Query {
        heap,
        sample: Sample {
            region: None,
            buffer,
            frame: 0,
            name,
            format: 0,
            width: 1,
            rows: 1,
            depth: 1,
            bpp: std::mem::size_of::<D3D12_QUERY_DATA_PIPELINE_STATISTICS>(),
            motion: None,
        },
    })
}
impl Query {
    pub(super) fn finish(self, list: &HostList) {
        // SAFETY: paired with begin on this list. The private destination is
        // COPY_DEST, aligned at zero, and held until GPU completion.
        unsafe {
            list.list
                .EndQuery(self.heap.as_ref(), D3D12_QUERY_TYPE_PIPELINE_STATISTICS, 0);
            list.list.ResolveQueryData(
                self.heap.as_ref(),
                D3D12_QUERY_TYPE_PIPELINE_STATISTICS,
                0,
                1,
                &self.sample.buffer,
                0,
            );
        }
        list.hold(Box::new(self.heap));
        list.lighting_probe(Probe(Some(self.sample)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn watches_suballocations_and_aliases() {
        let r = Range {
            title: 50,
            id: 1,
            gpu: 800,
            bytes: 100,
            frame: 0,
        };
        assert_eq!(r.intersection(760, 150), Some((40, 100)));
        assert_eq!(r.intersection(870, 60), Some((0, 30)));
        assert_eq!(r.intersection(900, 60), None);
        assert_eq!(r.delta(49, None, 2), Some(-1));
        assert_eq!(r.delta(2000, Some(899), 4), Some(99));
        assert_eq!(r.delta(150, Some(900), 16), None);
        assert_eq!(r.delta(51, Some(810), 0), None);
        assert_eq!(r.delta(u64::MAX - 3, None, 12), None);
    }
    #[test]
    fn reused_title_address_is_not_a_physical_write() {
        let r = Range { title: 50, id: 1, gpu: 800, bytes: 100, frame: 0 };
        assert_eq!(r.delta(50, Some(3000), 128), None);
        assert_eq!(r.delta(50, Some(880), 128), Some(80));
        assert_eq!(r.intersection(880, 128), Some((0, 20)));
    }
}
