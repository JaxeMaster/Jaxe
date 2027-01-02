//! A small allocation can search the same bucket twice. Stop both
//! searches at a failed self-tag, before reading the size or next link.
//! Returning a miss lets the owner try other buckets or report exhaustion.
//! Do not repair a link or return a best-fit candidate next to a bad link.

struct Search {
    check: usize,
    mismatch: u8,
    miss: usize,
}

// Each check compares the low address word with the node tag. In the
// first search RAX is still zero. The second must clear the saved best
// match and restore its two saved registers before returning.
const SEARCHES: [Search; 2] = [
    Search { check: 0x55A_A549, mismatch: 0x2D, miss: 0x55A_A579 },
    Search { check: 0x55A_A5A8, mismatch: 0x3F, miss: 0x55A_A58F },
];

impl Search {
    fn branch(&self, displacement: u8) -> [u8; 4] {
        [0x39, 0x09, 0x75, displacement]
    }

    fn replacement(&self) -> [u8; 4] {
        let delta = self.miss as isize - (self.check + 4) as isize;
        self.branch(i8::try_from(delta).expect("short bucket miss") as u8)
    }
}

pub(super) fn install(hash: &str, base: usize) {
    if hash != jaxe_game::KNOWN_BUILDS[0].blake3 {
        return;
    }
    // SAFETY: this exact image is mapped and its threads have not started.
    // Check both returns before changing the first search. A modified
    // image must keep its own control flow.
    let matches = |at: usize, code: &[u8]| unsafe {
        std::slice::from_raw_parts((base + at) as *const u8, code.len()) == code
    };
    if !matches(SEARCHES[0].miss, &[0xC3])
        || !matches(SEARCHES[1].miss, &[0x31, 0xC0, 0x5F, 0x5E, 0xC3])
        || !SEARCHES.iter().all(|s| matches(s.check, &s.branch(s.mismatch)))
    {
        tracing::warn!("allocator: bucket search differs, keeping original checks");
        return;
    }
    // Install best-fit first. If the first-fit installation fails, its
    // original stop still applies and best-fit remains independently safe.
    for s in SEARCHES.iter().rev() {
        // SAFETY: whole compare and conditional branch. The success path,
        // frame layout and node contents are unchanged.
        if let Err(e) = unsafe {
            jaxe_loader::patch(base + s.check, &s.branch(s.mismatch), &s.replacement())
        } {
            tracing::warn!(error = %e, "allocator: could not install bucket rejection");
            break;
        }
    }
}

#[test]
fn failed_tag_returns_a_miss_in_both_searches_and_success_falls_through() {
    for s in &SEARCHES {
        let code = s.replacement();
        assert_eq!(&code[..3], &[0x39, 0x09, 0x75]);
        assert_eq!((s.check + 4).wrapping_add_signed(code[3] as i8 as isize), s.miss);
        assert_ne!(code[3], s.mismatch);
    }
    assert_eq!(SEARCHES[0].replacement()[3], 0x2C);
    assert_eq!(SEARCHES[1].replacement()[3], 0xE3);
}
