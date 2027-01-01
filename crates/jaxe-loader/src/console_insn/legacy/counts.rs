//! Only change the derived image before Windows maps it. Use equivalent
//! native AVX instructions when possible. Keep records for count operations
//! which would otherwise silently decode as different instructions.
use super::*;
use crate::PreparedImage;
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Site {
    rva: u32,
    len: u8,
    original: [u8; 15],
}
pub(crate) struct CopyImage {
    pub(crate) bytes: Vec<u8>,
    sites: Vec<Site>,
    pub(super) native: usize,
    pub(crate) candidates: functions::Candidates,
}
const MARKER: [u8; 2] = [0x0f, 0x0b];

pub(crate) fn prepare_legacy(p: &PreparedImage) -> Result<Option<CopyImage>> {
    match CHOSEN.get() {
        Some(Some(m)) => prepare(p, *m),
        _ => Ok(None),
    }
}

fn prepare(p: &PreparedImage, m: Missing) -> Result<Option<CopyImage>> {
    let mut sites = Vec::new();
    let mut native = 0;
    let mut candidates = functions::Candidates::new(p);
    let mut out = None;
    let mut ranges: Vec<(usize, usize, usize)> = Vec::new();
    for section in &p.info.sections {
        // Only file-backed executable code. Exclude writable data, section
        // padding, and sections which the loader discards.
        if section.characteristics & 0xa200_0020 != 0x2000_0020 {
            continue;
        }
        let at = section.file_offset as usize;
        let size = section.virtual_size.min(section.file_size) as usize;
        ensure!(
            section.rva as usize + size <= p.info.size_of_image as usize
                && at + size <= p.bytes.len(),
            "invalid legacy code range"
        );
        if size == 0 {
            continue;
        }
        let memory = section.rva as usize;
        ensure!(
            ranges
                .iter()
                .all(|&(f, r, n)| (at + size <= f || f + n <= at)
                    && (memory + size <= r || r + n <= memory)),
            "overlapping legacy code sections"
        );
        ranges.push((at, memory, size));
        let bytes = &p.bytes[at..at + size];
        let mut decoder = Decoder::with_ip(64, bytes, section.rva.into(), DecoderOptions::NONE);
        while decoder.can_decode() {
            let start = decoder.position();
            let ins = decoder.decode();
            if let Some(repl) = super::native::replacement(&ins, &bytes[start..decoder.position()])
            {
                let target = out.get_or_insert_with(|| p.bytes.clone());
                target[at + start..at + decoder.position()].copy_from_slice(&repl[..ins.len()]);
                native += 1;
                continue;
            }
            candidates.record(&ins);
            if !matches!(
                (ins.mnemonic(), m.tzcnt, m.lzcnt),
                (Mnemonic::Tzcnt, true, _) | (Mnemonic::Lzcnt, _, true)
            ) {
                continue;
            }
            let mut original = [0; 15];
            original[..ins.len()].copy_from_slice(&bytes[start..decoder.position()]);
            ensure!(sites.len() < 65536, "too many legacy count sites");
            sites.push(Site {
                rva: ins.ip() as u32,
                len: ins.len() as u8,
                original,
            });
            let target = out.get_or_insert_with(|| p.bytes.clone());
            target[at + start..at + start + 2].copy_from_slice(&MARKER);
        }
    }
    sites.sort_unstable_by_key(|s| s.rva);
    ensure!(
        sites
            .windows(2)
            .all(|p| p[0].rva + u32::from(p[0].len) <= p[1].rva),
        "overlapping legacy count sites"
    );
    Ok(out.map(|bytes| CopyImage {
        bytes,
        sites,
        native,
        candidates,
    }))
}

// The dispatcher cannot wait for the loader lock. Keep site records immutable
// for the process lifetime, retire only their base and reuse identical lists.
struct List {
    base: AtomicUsize,
    sites: Box<[Site]>,
}
static TABLES: [OnceLock<List>; 128] = [const { OnceLock::new() }; 128];

pub(crate) fn register(base: usize, copy: CopyImage) -> Result<()> {
    let n = copy.sites.len();
    tracing::info!(
        counts = n,
        native = copy.native,
        "legacy AVX image prepared"
    );
    if n == 0 {
        return Ok(());
    }
    for slot in &TABLES {
        if let Some(t) = slot.get() {
            let old = t.base.load(Ordering::Acquire);
            if (old == 0 || old == base)
                && *t.sites == copy.sites[..]
                && t.base
                    .compare_exchange(old, base, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                return Ok(());
            }
        } else {
            slot.set(List {
                base: AtomicUsize::new(base),
                sites: copy.sites.into_boxed_slice(),
            })
            .map_err(|_| anyhow::anyhow!("concurrent legacy image registration"))?;
            tracing::info!(n, "registered legacy count instructions");
            return Ok(());
        }
    }
    anyhow::bail!("too many distinct legacy images")
}
pub(crate) fn unmapped(base: usize) {
    if !selected() {
        return;
    }
    for t in TABLES.iter().filter_map(OnceLock::get) {
        let _ = t
            .base
            .compare_exchange(base, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}
pub(super) fn original(ip: u64) -> Option<Instruction> {
    // A count marker is shorter than its original instruction. Validate
    // the whole original against this registered executable region before
    // checking the bytes. Do not query the same region twice more.
    let page = bmi::title_page(ip, 15)?;
    let base = page.base;
    let offset = u32::try_from((ip as usize).checked_sub(base)?).ok()?;
    let t = TABLES
        .iter()
        .filter_map(OnceLock::get)
        .find(|t| t.base.load(Ordering::Acquire) == base)?;
    let site = t
        .sites
        .get(t.sites.binary_search_by_key(&offset, |s| s.rva).ok()?)?;
    let n = usize::from(site.len);
    let mut bytes = [0u8; 15];
    if n > page.remaining {
        return None;
    }
    read_checked(ip, &mut bytes[..n])?;
    if bytes[..2] != MARKER || bytes[2..n] != site.original[2..n] {
        return None;
    }
    let ins = Decoder::with_ip(64, &site.original[..n], ip, DecoderOptions::NONE).decode();
    (ins.len() == n && matches!(ins.mnemonic(), Mnemonic::Tzcnt | Mnemonic::Lzcnt)).then_some(ins)
}
