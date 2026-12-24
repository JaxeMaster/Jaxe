//! A proof for the format 53 decoder only. Never read a write-combined
//! mapping or infer the original upload from a later read of title memory.

pub(super) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("JAXE_RT_EXACT_PACKED_REUSE").as_deref() == Ok("1"))
}

fn word(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

// Bound both the scratch space and the work per upload. An unrecognised
// layout falls back to the existing conservative estimate.
fn layout(header: &[u8], len: usize) -> Option<(usize, usize)> {
    let blocks = word(header, 0) & 0x1ffff;
    let words = word(header, 4);
    if !(1..=2048).contains(&blocks) || !(1..=65536).contains(&words) {
        return None;
    }
    let first = 12 + blocks * 16;
    let indices = first + words * 4;
    (indices + 4 <= len).then_some((first, indices))
}

// Mirror rt::DECODE. Check every declared triangle, even if a particular
// dispatch uses fewer. Swapping the first and last corner preserves the set.
fn fits(bytes: &[u8]) -> bool {
    if bytes.len() < 8 {
        return false;
    }
    let Some((first, indices)) = layout(bytes, bytes.len()) else {
        return false;
    };
    for offset in (first..indices).step_by(4) {
        let tri = word(bytes, offset);
        let record = 12 + 16 * (tri >> 21);
        if record >= first {
            return false;
        }
        let base = ((word(bytes, record) << 2) & 0x10000) | (word(bytes, record + 4) & 0xffff);
        let last = (tri & 127).max((tri >> 7) & 127).max((tri >> 14) & 127);
        // u16at loads the entire aligned dword, including the other half.
        if indices + ((base + last) / 2 + 1) * 4 > bytes.len() {
            return false;
        }
    }
    true
}

pub(super) fn snapshot(system: usize, len: usize) -> Option<Vec<u8>> {
    if !(36..=524288).contains(&len) {
        return None;
    }
    // This first read only filters out unrelated pieces. The proof uses
    // the same owned bytes copied into the direct or staged upload below.
    let mut header = [0; 8];
    let src = system as *const u8;
    if !crate::host::read_title(src, &mut header) || layout(&header, len).is_none() {
        return None;
    }
    let mut bytes = vec![0; len];
    (crate::host::read_title(src, &mut bytes) && fits(&bytes)).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(tri: u32) -> Vec<u8> {
        [1u32, 1, 0, 0, 0, 0, 0, tri, 0x10000, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    #[test]
    fn every_corner_needs_the_entire_last_word() {
        for shift in [0, 7, 14] {
            let bytes = mesh(2 << shift);
            assert!(fits(&bytes));
            for n in 0..bytes.len() {
                assert!(!fits(&bytes[..n]));
            }
            assert!(fits(&mesh(3 << shift)));
            assert!(!fits(&mesh(4 << shift)));
        }
    }

    #[test]
    fn invalid_blocks_high_base_and_truncated_tables_fail_closed() {
        assert!(!fits(&mesh(1 << 21)));
        let mut bytes = mesh(0);
        bytes[13] = 0x40;
        assert!(!fits(&bytes));
        bytes.resize(32 + 2 * 65536 + 4, 0);
        assert!(fits(&bytes));
        bytes[16] = 2;
        assert!(!fits(&bytes));
        for at in [0, 4] {
            for value in [0u32, u32::MAX] {
                let mut bytes = mesh(0);
                bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
                assert!(!fits(&bytes));
            }
        }
        let mut bytes = mesh(0);
        bytes[4] = 2;
        bytes[32] = 127;
        assert!(!fits(&bytes));
    }
}
