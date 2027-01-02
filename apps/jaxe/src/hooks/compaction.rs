//! Compaction removes a free block, slides a live allocation into its
//! place and can then unlink a second free block. Validate both removals
//! before the first one so that a bad link cannot leave a half-moved heap.

use crate::rain::MappedCache;

const BEGIN: usize = 0x4F8_75BA;
const EXIT: usize = 0x4F8_76E3;
const ARENA: usize = 0x9E4_E9D8;
const UNLINK: usize = 0x4DD_64B0;
const ORIGINAL: [u8; 19] = [
    0x48, 0x8D, 0x0D, 0x17, 0x74, 0xEC, 0x04, // arena
    0x48, 0x89, 0xDA,                         // free block
    0x4C, 0x8D, 0x7B, 0x10,                   // payload
    0xE8, 0xE3, 0xEE, 0xE4, 0xFF,             // unlink
];

struct Arena {
    start: usize,
    end: usize,
    head: usize,
    pages: MappedCache,
}

impl Arena {
    fn contains(&mut self, at: usize, len: usize) -> bool {
        at >= self.start && at % 8 == 0 && at % 16 == self.start % 16
            && at.checked_add(len).is_some_and(|end| end <= self.end)
            && self.pages.check(at, len, true)
    }

    // SAFETY: the compactor has exclusive access to this arena. Each
    // link must lead to a whole free header that points back to us.
    unsafe fn linked(&mut self, at: usize) -> bool {
        if !self.contains(at, 32) {
            return false;
        }
        unsafe {
            let prev = *((at + 16) as *const usize);
            let next = *((at + 24) as *const usize);
            if prev == at || next == at || (prev != 0 && prev == next) {
                return false;
            }
            let left = if prev == 0 {
                at == self.head
            } else {
                self.contains(prev, 32) && *((prev + 24) as *const usize) == at
            };
            left && (next == 0 || (self.contains(next, 32) && *((next + 16) as *const usize) == at))
        }
    }

    // SAFETY: called under the same ownership as linked(). The low
    // header bit above the tag distinguishes in-use from free.
    unsafe fn can_move(&mut self, free: usize, live: usize) -> bool {
        if !unsafe { self.linked(free) } || live <= free || !self.contains(live, 16) {
            return false;
        }
        // The later neighbor calculation uses the unmasked free size.
        if (unsafe { *(free as *const usize) } >> 16) != live - free - 16 {
            return false;
        }
        let header = unsafe { *(live as *const usize) };
        let span = (header >> 16) & !15;
        let Some(after) = (live + 16).checked_add(span) else {
            return false;
        };
        if after == self.end {
            return true;
        }
        if !self.contains(after, 16) {
            return false;
        }
        unsafe { *(after as *const usize) & 0x10000 != 0 || self.linked(after) }
    }
}

unsafe extern "system" fn begin(arena: usize, free: usize, live: usize) -> u8 {
    // SAFETY: the original code owns the active compacting arena and
    // supplies the same free block and its physical neighbor.
    unsafe {
        let mut state = Arena {
            start: *(arena as *const usize),
            end: *((arena + 8) as *const usize),
            head: *((arena + 24) as *const usize),
            pages: MappedCache::new(),
        };
        if !state.can_move(free, live) {
            return 0;
        }
        let unlink: unsafe extern "system" fn(usize, usize) =
            std::mem::transmute(arena - ARENA + UNLINK);
        unlink(arena, free);
    }
    1
}

pub(super) fn install(hash: &str, base: usize) {
    if hash != jaxe_game::KNOWN_BUILDS[0].blake3 {
        return;
    }
    let mut stub = vec![0x48, 0xB9];
    stub.extend((base + ARENA).to_le_bytes());
    stub.extend([0x48, 0x89, 0xDA, 0x49, 0x89, 0xE8]); // rdx = rbx, r8 = rbp
    stub.extend([0x48, 0xB8]);
    stub.extend((begin as *const () as usize).to_le_bytes());
    stub.extend([0xFF, 0xE0]);
    let mut tail = vec![0x84, 0xC0, 0x0F, 0x84]; // test al, al / jz exit
    tail.extend(((EXIT - (BEGIN + 5 + 8)) as u32).to_le_bytes());
    tail.extend([0x4C, 0x8D, 0x7B, 0x10]); // r15 = payload
    // SAFETY: complete setup and call, before execution. Failure uses
    // the original early return before any list or payload change.
    if let Err(e) = unsafe {
        jaxe_loader::call_stub_with_tail(base + BEGIN, &ORIGINAL, &stub, &tail)
    } {
        tracing::warn!(error = %e, "compaction: could not install link checks");
    }
}

#[test]
fn broken_second_unlink_prevents_the_move_before_either_block_changes() {
    let mut heap = [0usize; 12];
    let start = heap.as_mut_ptr() as usize;
    let mut arena = Arena { start, end: start + 96, head: start, pages: MappedCache::new() };
    heap[0] = 16 << 16;
    heap[3] = start + 64;
    heap[4] = 17 << 16;
    heap[10] = start;
    // SAFETY: three complete local blocks and only in-range reads.
    unsafe {
        assert!(arena.can_move(start, start + 32));
        heap[10] = usize::MAX;
        let before = heap;
        assert!(!arena.can_move(start, start + 32));
        assert_eq!(heap, before);
        heap[3] = 0;
        heap[10] = start + 128;
        std::hint::black_box(&heap);
        assert!(!arena.can_move(start, start + 32));
        heap[8] = 1 << 16;
        std::hint::black_box(&heap);
        assert!(arena.can_move(start, start + 32));
    }
}
