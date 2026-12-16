//! Same-list ExecuteIndirect records for the two irradiance work lists.
//! No edits to game counters, argument records, or work lists.
use super::*;

pub(crate) const TEMPORAL: &str = "34fb51b8a0312e82";
const ARG_OFFSET: u64 = 64 * 4;
const RECORD: u64 = 12;
const STRIDE: u64 = 32;
const GUARD_WORDS: usize = 6;
pub(super) const WORDS: usize = 64 + GUARD_WORDS;

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("JAXE_IRRADIANCE_GUARD").as_deref() == Ok("1");
        let ordered = std::env::var("JAXE_ASYNC_COMPUTE").as_deref() == Ok("0");
        if asked && !ordered {
            tracing::warn!("AMD irradiance guard requires the ordered graphics queue");
        }
        asked && ordered
    })
}

#[derive(Default)]
pub(crate) struct Pair(Option<(u64, u64)>);

impl Pair {
    pub(crate) fn observe(&mut self, selector: Option<u32>, id: u64, offset: u64) -> bool {
        let prior = self.0.take();
        match selector {
            Some(15) => {
                self.0 = Some((id, offset));
                true
            }
            Some(16) => prior.is_some_and(|(first_id, first)| {
                first_id == id && first.checked_add(STRIDE) == Some(offset)
            }),
            _ => false,
        }
    }
}

// One immutable upload, retained for the whole lifetime of the GPU buffer.
pub(super) fn zeros() -> Option<&'static ID3D12Resource> {
    static ZERO: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    let host = crate::host::host()?;
    ZERO.get_or_init(|| {
        let (buffer, dst) = host.upload_buffer(crate::hostmem::Pool::Upload, 2 * RECORD)?;
        // SAFETY: this new upload is mapped for exactly the requested range.
        unsafe { std::ptr::write_bytes(dst, 0, (2 * RECORD) as usize) };
        Some(buffer)
    })
    .as_ref()
}

fn copy(list: &HostList, src: &ID3D12Resource, at: u64, dest: u64, bytes: u64) {
    let Some(dst) = stats::buffer() else { return };
    crate::barriers::wait(list, crate::barriers::Wait::CopyBefore);
    // SAFETY: the ExecuteIndirect source is retained by its list. Zero and
    // counter allocations live until shutdown. Both ranges are bounded.
    unsafe {
        list.list
            .CopyBufferRegion(dst, ARG_OFFSET + dest, src, at, bytes)
    };
    crate::barriers::wait(list, crate::barriers::Wait::CopyAfter);
}

pub(crate) fn clear(list: &HostList) {
    if let Some(empty) = zeros() {
        copy(list, empty, 0, 0, 2 * RECORD);
    }
}

pub(crate) fn observe(
    list: &HostList,
    selector: Option<u32>,
    id: u64,
    offset: u64,
    src: &ID3D12Resource,
    at: u64,
) {
    if !enabled() || !stats::ready() || list.kind != crate::allocators::DIRECT {
        return;
    }
    // SAFETY: the caller holds this live ExecuteIndirect buffer.
    let desc = unsafe { src.GetDesc() };
    let valid = desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER
        && at.is_multiple_of(4)
        && at.checked_add(RECORD).is_some_and(|end| end <= desc.Width);
    let slot = if valid { selector } else { None };
    if !list.irradiance_call(slot, id, offset) {
        clear(list);
        return;
    }
    if slot == Some(15) {
        // A missing second call must not inherit the previous pair.
        clear(list);
        copy(list, src, at, 0, RECORD);
    } else {
        copy(list, src, at, RECORD, RECORD);
    }
}

static EVENTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub(super) fn record(hash: &str, a: &stats::Counters, b: &stats::Counters, frame: u64) {
    if !enabled() || hash != TEMPORAL {
        return;
    }
    let mut delta = [0u32; 5];
    for (i, total) in EVENTS.iter().enumerate() {
        delta[i] = b[56 + i].wrapping_sub(a[56 + i]);
        total.fetch_add(u64::from(delta[i]), Relaxed);
    }
    if delta[0] != 0 {
        let [detected, eligible, diffuse, specular, transmission] = delta;
        tracing::info!(
            frame,
            first = a[64],
            second = a[67],
            detected,
            eligible,
            diffuse,
            specular,
            transmission,
            "AMD irradiance guard: split detected and pixels changed"
        );
    }
}
pub(super) fn report() {
    if !enabled() {
        return;
    }
    let [detected, eligible, diffuse, specular, transmission] =
        EVENTS.each_ref().map(|n| n.swap(0, Relaxed));
    if detected != 0 {
        tracing::info!(
            detected,
            eligible,
            diffuse,
            specular,
            transmission,
            "AMD irradiance guard: GPU totals"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_matching_pair_can_arm() {
        let mut pair = Pair::default();
        assert!(!pair.observe(Some(16), 1, 640));
        assert!(pair.observe(Some(15), 1, 608));
        assert!(pair.observe(Some(16), 1, 640));
        assert!(!pair.observe(Some(16), 1, 640));
        assert!(pair.observe(Some(15), 1, 608));
        assert!(!pair.observe(Some(16), 2, 640));
        assert!(pair.observe(Some(15), 1, 608));
        assert!(!pair.observe(Some(16), 1, 644));
        assert!(pair.observe(Some(15), 1, 608));
        assert!(!pair.observe(None, 1, 640));
        assert!(!pair.observe(Some(16), 1, 640));
    }
}
