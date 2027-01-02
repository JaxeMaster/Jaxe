//! Record offsets are in floats. A vector following a scalar can start
//! at any four-byte offset on either side of this copy.

const COPY: usize = 0x4DB_9C3E;
const ALIGNED: [u8; 15] = [
    0xC4, 0x81, 0x78, 0x28, 0x04, 0xA7, // vmovaps xmm0, [r15 + r12*4]
    0x41, 0xFF, 0xC1,                   // inc r9d
    0xC4, 0x81, 0x78, 0x29, 0x04, 0x9E, // vmovaps [r14 + r11*4], xmm0
];

const fn unaligned() -> [u8; 15] {
    let mut copy = ALIGNED;
    copy[3] = 0x10; // vmovups load
    copy[12] = 0x11; // vmovups store
    copy
}

pub(super) fn install(hash: &str, base: usize) {
    if hash != jaxe_game::KNOWN_BUILDS[0].blake3 {
        return;
    }
    // SAFETY: compare the full copy before title execution. Both moves
    // retain their width, register, effective address and instruction size.
    if let Err(e) = unsafe { jaxe_loader::patch(base + COPY, &ALIGNED, &unaligned()) } {
        tracing::warn!(error = %e, "packed vectors: could not install unaligned copy");
    }
}

#[test]
fn packed_copy_accepts_unaligned_addresses_without_changing_the_stride_or_counter() {
    let copy = unaligned();
    assert_eq!(&copy[..6], &[0xC4, 0x81, 0x78, 0x10, 0x04, 0xA7]);
    assert_eq!(&copy[6..9], &ALIGNED[6..9]);
    assert_eq!(&copy[9..], &[0xC4, 0x81, 0x78, 0x11, 0x04, 0x9E]);
}
