//! RX 6000: keep texture derivatives across the first cut without reintroducing
//! the descriptor retry loops that motivated the s_mov rules in code.rs.
use crate::emit::{self, HostShader, lower};
use crate::structure::{Atom, Bool, LaneExit};
use crate::{Container, NativeProgram, io, ir, resource, structure};

/// Offset of the first post-kill s_wqm and number of independent descriptor loads.
fn site(hash: u64) -> Option<(usize, usize)> {
    match hash {
        0x59b1_ba49_4f18_c894 => Some((0x3a8, 12)),
        0xb8ca_32a6_899b_87fb => Some((0x3b0, 12)),
        0x1640_0b2f_082a_2006
        | 0x1a2d_33fc_acdd_8389
        | 0x4921_6da6_a6b1_8a20
        | 0x777e_24cf_dcf9_fe92
        | 0x790b_97cc_ee50_deee
        | 0x915b_880f_058c_9d6f
        | 0x9a82_6980_c056_8e8c
        | 0xa94d_ef4e_8f31_66b6
        | 0xb3c8_d5bd_b2d6_f4cd
        | 0xcd27_047f_3cc5_f9f8
        | 0xd1d7_dfe5_4adf_d53e
        | 0xebb1_7823_7a20_59dc => Some((0xb8, 1)),
        _ => None,
    }
}

pub fn selected(hash: u64) -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("JAXE_RX6000_QUAD_EDGES").is_ok_and(|s| s.trim() == "1")
    });
    *ON && site(hash).is_some() && emit::guard_pixel_lanes()
}

/// Only the fallthrough of s_cbranch_scc0 reaches this pair. The guarded
/// branch already rejected empty quads. There s_wqm(live) is all ones for
/// this quad, so EXEC = saved & wqm(live) is just saved. Keep the s_wqm read
/// for kill recognition, but don't invent a second independent quad predicate.
fn restore(code: &mut [u8], original: &[u8], at: usize) -> Option<()> {
    let read =
        |bytes: &[u8], i: usize| Some(u32::from_le_bytes(bytes.get(i..)?.first_chunk().copied()?));
    let wqm = read(original, at)?;
    let mov = 0xbe84_0400 | (wqm & 0xff); // s_mov_b64 s[4:5], live
    let and = 0x87fe_0400; // s_and_b64 exec, s[0:1], s[4:5]
    if wqm & 0xffff_ff00 != 0xbe84_0a00
        || read(code, at)? != mov
        || read(code, at.checked_sub(4)?)? >> 16 != 0xbf84 // s_cbranch_scc0
        || read(code, at + 4)? != and
    {
        return None;
    }
    code[at..at + 4].copy_from_slice(&wqm.to_le_bytes());
    code[at + 4..at + 8].copy_from_slice(&0x87fe_0000u32.to_le_bytes()); // saved & saved
    Some(())
}

/// On any failed proof or emission, the caller still has the original guarded IR.
pub(crate) fn translate(c: &Container, native: &NativeProgram, hash: u64) -> Option<HostShader> {
    let (at, count) = site(hash)?;
    let mut code = native.patched_code();
    restore(&mut code, &native.code, at)?;
    let p = ir::build(&code, native.wave64, native.vgprs).ok()?;
    let mut st = structure::structure(&p).ok()?;
    let entry = p.blocks.iter().position(|b| b.offset == at)?;
    let block = &p.blocks[entry];
    let &[kill] = block.preds.as_slice() else {
        return None;
    };
    let LaneExit::Branch {
        when, not_taken, ..
    } = st.exits[kill]
    else {
        return None;
    };
    let (Atom::QuadLive(live), Bool::TRUE, Bool::FALSE) = st.bools.node(when)? else {
        return None;
    };
    if !native.wave64
        || not_taken != entry
        || block.insts.first()?.reads.first()?.1 != live
        || !lower::quad_blocks(&st)?[kill]
    {
        return None;
    }
    st.prepare_helper_exits(&p).ok()?;
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).ok()?;
    if res.waterfall.loads.len() != count
        || res.waterfall.compares.len() != count
        || res.waterfall.reads.len() != count
    {
        return None;
    }
    let io = io::raise(&p, native).ok()?;
    emit::emit(c, native, &p, &st, &io, &res).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_requires_the_guarded_branch_and_saved_mask() {
        let original = [0xbf84_0002u32, 0xbe84_0a2c, 0x87fe_0400]
            .map(u32::to_le_bytes)
            .concat();
        let mut code = original.clone();
        code[5] = 4;
        for byte in [2, 4, 9] {
            let mut other = code.clone();
            other[byte] ^= 1;
            let before = other.clone();
            assert!(restore(&mut other, &original, 4).is_none());
            assert_eq!(other, before);
        }
        restore(&mut code, &original, 4).unwrap();
        assert_eq!(code[..8], original[..8]);
        assert_eq!(code[8..], 0x87fe_0000u32.to_le_bytes());
        assert!(site(0xb375_6505_5f2f_7d3b).is_none());
    }
}
