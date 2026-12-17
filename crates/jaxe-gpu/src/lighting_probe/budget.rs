//! Optional capture of the irradiance allocation limit. The two shaders read
//! dword 7 through *different* descriptors. Do not infer either value from the
//! other. Read only the CBV source shadow, not arbitrary title memory. The
//! descriptor selected by the shader may point at a separate scratch copy.
use super::*;

const ALLOC: &str = "7f29f243f0128590";
const UPDATE: &str = "5ff1c28eb25904c0";
const SCHEDULE: &str = "29cb081b31c4db70";
const TABLE: u64 = 88;
const WORDS: usize = TABLE as usize / 4;
const PREFIX: &str = "irr_limit_";

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_IRRADIANCE_LIMIT_TRACE").as_deref() == Ok("1"))
        && crate::flash::monitor()
        && !chain_enabled()
}

// (count table, CBV holding the limit), entries of descriptor table 1.
fn layout(hash: &str) -> Option<(u32, Option<u32>)> {
    Some(match hash {
        ALLOC => (1, Some(2)),
        UPDATE => (15, Some(20)),
        SCHEDULE => (8, None),
        _ => return None,
    })
}

pub(crate) fn entries(hash: &str) -> impl Iterator<Item = u32> {
    layout(hash)
        .into_iter()
        .flat_map(|(table, cb)| std::iter::once(table).chain(cb))
}

pub(super) struct Pending {
    counts: ID3D12Resource,
    offset: u64,
    sample: Sample,
}

fn span(s: &crate::shadow::Found, address: u64, len: u64) -> Option<u64> {
    s.offset_in(address)?;
    if s.left(address) < len {
        return None;
    }
    // SAFETY: the live shadow owns this buffer.
    let (base, width) = unsafe { (s.buffer.GetGPUVirtualAddress(), s.buffer.GetDesc().Width) };
    let start = s.gpu(address).checked_sub(base)?;
    (start.checked_add(len)? <= width).then_some(start)
}

fn source(view: Option<&View>) -> (String, Option<(ID3D12Resource, u64)>) {
    let Some(View::Constant(a, n)) = view else {
        return ("unresolved".into(), None);
    };
    if *a == 0 || *n < 32 {
        return ("null_or_short".into(), None);
    }
    let Some(s) = crate::shadow::found(*a, 32) else {
        return ("no_shadow".into(), None);
    };
    let Some(off) = span(&s, *a, 32) else {
        return ("out_of_range".into(), None);
    };
    if !s.fed() && !s.owned() {
        return ("scratch".into(), None);
    }
    (
        format!("buf{}_off{off}", s.id()),
        Some((s.buffer.clone(), off + 28)),
    )
}

pub(super) fn begin(list: &HostList, hash: &str, views: &[Named]) -> Option<Pending> {
    let (entry, cb) = layout(hash)?;
    let get = |e| {
        views
            .iter()
            .find(|n| n.slot == 1 && n.entry == e)
            .map(|n| &n.view)
    };
    let Some((s, a, TABLE)) = get(entry).and_then(crate::descriptor::host::buffer_copy) else {
        chain::rejected(hash, "irradiance count table unavailable");
        return None;
    };
    let Some(offset) = span(&s, a, TABLE) else {
        chain::rejected(hash, "irradiance count table out of bounds");
        return None;
    };
    let (binding, limit) = cb
        .map(|e| source(get(e)))
        .unwrap_or_else(|| ("unused".into(), None));
    let Some(buffer) = acquire() else {
        chain::rejected(hash, "irradiance limit pool full");
        return None;
    };
    let width = 2 * WORDS + usize::from(limit.is_some());
    let name = format!(
        "{PREFIX}{hash}_d{}_buf{}_off{offset}_cb_{binding}",
        chain::dispatch_id(),
        s.id()
    );
    crate::barriers::wait(list, crate::barriers::Wait::CopyBefore);
    list.keep(&s.buffer);
    list.keep(&buffer);
    // SAFETY: checked table and dword extents. Pending crosses dispatch and
    // passes the readback to Probe on this list. Sources are retained too.
    unsafe {
        list.list
            .CopyBufferRegion(&buffer, 0, &s.buffer, offset, TABLE);
    }
    if let Some((src, off)) = limit {
        list.keep(&src);
        unsafe {
            list.list.CopyBufferRegion(&buffer, 2 * TABLE, &src, off, 4);
        }
    }
    crate::barriers::wait(list, crate::barriers::Wait::CopyAfter);
    Some(Pending {
        counts: s.buffer.clone(),
        offset,
        sample: Sample {
            region: None,
            buffer,
            frame: 0,
            name,
            format: 0,
            width,
            rows: 1,
            depth: 1,
            bpp: 4,
            motion: None,
        },
    })
}

impl Pending {
    pub(super) fn finish(self, list: &HostList) {
        crate::barriers::wait(list, crate::barriers::Wait::CopyBefore);
        // SAFETY: same retained source span as begin, second half of readback.
        unsafe {
            list.list.CopyBufferRegion(
                &self.sample.buffer,
                TABLE,
                &self.counts,
                self.offset,
                TABLE,
            );
        }
        crate::barriers::wait(list, crate::barriers::Wait::CopyAfter);
        list.lighting_probe(Probe(Some(self.sample)));
    }
}

fn decode(data: &[u32]) -> Option<(&[u32], &[u32], Option<u32>)> {
    if !matches!(data.len(), 44 | 45) {
        return None;
    }
    Some((
        &data[..WORDS],
        &data[WORDS..2 * WORDS],
        data.get(2 * WORDS).copied(),
    ))
}

pub(super) fn is_sample(name: &str) -> bool {
    name.starts_with(PREFIX)
}
pub(super) fn retire(item: &Sample) -> Option<()> {
    let mut ptr = std::ptr::null_mut();
    let range = D3D12_RANGE {
        Begin: 0,
        End: item.width * 4,
    };
    // SAFETY: only called on a submitted and retired, one-row sample.
    // The optional limit is included only when its copy was recorded.
    let mut words = [0u32; 2 * WORDS + 1];
    let data = words.get_mut(..item.width)?;
    unsafe {
        item.buffer.Map(0, Some(&range), Some(&mut ptr)).ok()?;
        if !ptr.is_null() {
            std::ptr::copy_nonoverlapping(
                ptr.cast::<u8>(),
                data.as_mut_ptr().cast::<u8>(),
                range.End,
            );
        }
        item.buffer
            .Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
    }
    if ptr.is_null() {
        return None;
    }
    let (pre, post, limit) = decode(data)?;
    let tag = item.name.strip_prefix(PREFIX)?;
    let frame = item.frame;
    let requests = pre[11];
    let selected = post[2];
    let predicted = if tag.starts_with(ALLOC) {
        limit.map(|cap| cap.min(requests))
    } else {
        None
    };
    let changed = (0..WORDS).fold(0u32, |bits, i| bits | (u32::from(pre[i] != post[i]) << i));
    tracing::info!(frame,tag,requests,selected,source_limit=?limit,expected_from_source=?predicted,
        changed, before=?&pre[11..20],after=?&post[11..20],
        "AMD irradiance allocation");
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_tables_only() {
        assert_eq!(entries(ALLOC).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(entries(UPDATE).collect::<Vec<_>>(), [15, 20]);
        assert_eq!(entries(SCHEDULE).collect::<Vec<_>>(), [8]);
        assert_eq!(entries("f607780aa8e502d0").count(), 0);
    }
    #[test]
    fn missing_limit_is_distinct_from_zero() {
        let mut words = [0u32; 45];
        words[11] = 32335;
        words[WORDS + 15] = 384;
        assert!(decode(&words[..43]).is_none());
        let (pre, post, source) = decode(&words[..44]).unwrap();
        assert_eq!((pre[11], post[15], source), (32335, 384, None));
        assert_eq!(decode(&words).unwrap().2, Some(0));
        words[44] = u32::MAX;
        assert_eq!(decode(&words).unwrap().2, Some(u32::MAX));
    }
}
