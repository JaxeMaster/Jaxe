use crate::near;
use iced_x86::{Decoder, DecoderOptions, FlowControl, Mnemonic, Register};
use std::ops::Range;

pub const MAX_LEN: usize = 32;

#[derive(Clone, PartialEq, Eq)]
enum PrologueInsn {
    /// Non-RIP-relative sequential instruction copied verbatim.
    Raw(Vec<u8>),
    /// RIP-relative sequential instruction with a 4-byte displacement at `disp_offset`.
    RipRel {
        bytes: Vec<u8>,
        disp_offset: usize,
        aimed: usize,
    },
    /// Relative unconditional jump (`eb rel8` or `e9 rel32`) targeting outside the prologue.
    Jmp { aimed: usize },
    /// Relative conditional jump (`70..7f rel8` or `0f 80..8f rel32`) targeting outside the prologue.
    Jcc { cc: u8, aimed: usize },
    /// Direct relative call (`e8 rel32`) targeting outside the prologue.
    Call { aimed: usize },
}

#[derive(PartialEq, Eq)]
pub struct Prologue {
    pub reach: Range<usize>,
    steps: Vec<PrologueInsn>,
}

fn strip_branch_prefixes(bytes: &[u8]) -> Option<&[u8]> {
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            0x66 | 0x67 => return None,
            0x26 | 0x2E | 0x36 | 0x3E | 0x64 | 0x65 | 0xF0 | 0xF2 | 0xF3 | 0x40..=0x4F => {
                i += 1;
            }
            _ => break,
        }
    }
    Some(&bytes[i..])
}

impl Prologue {
    pub fn read(target: usize) -> Result<(Vec<u8>, Self), &'static str> {
        let page = jaxe_linux::mem::page_size();
        let page_rem = page - (target & (page - 1));
        let mut probe = [0u8; MAX_LEN];
        let probe_len = if crate::title_read::read(target as u64, &mut probe) {
            MAX_LEN
        } else {
            let fallback = page_rem.min(MAX_LEN);
            if fallback < 5 || !crate::title_read::read(target as u64, &mut probe[..fallback]) {
                return Err("target code is not readable");
            }
            fallback
        };
        let (length, prologue) =
            Self::plan(target, &probe[..probe_len], 5).ok_or("prologue cannot be relocated")?;
        Ok((probe[..length].to_vec(), prologue))
    }

    pub fn decode(address: usize, expected: &[u8]) -> Option<Self> {
        Self::plan(address, expected, expected.len()).map(|(_, plan)| plan)
    }

    fn plan(address: usize, bytes: &[u8], minimum: usize) -> Option<(usize, Self)> {
        if bytes.len() > MAX_LEN || minimum == 0 {
            return None;
        }
        let mut decoder = Decoder::with_ip(64, bytes, address as u64, DecoderOptions::NONE);
        let mut steps = Vec::new();
        while decoder.position() < minimum {
            let offset = decoder.position();
            let i = decoder.decode();
            if i.is_invalid() {
                return None;
            }
            let raw = &bytes[offset..decoder.position()];
            let aimed = i.near_branch_target() as usize;
            steps.push(match i.flow_control() {
                FlowControl::Next if i.mnemonic() != Mnemonic::Hlt => {
                    if i.is_ip_rel_memory_operand() && i.mnemonic() != Mnemonic::Nop {
                        let disp = decoder.get_constant_offsets(&i);
                        if i.memory_base() != Register::RIP || disp.displacement_size() != 4 {
                            return None;
                        }
                        PrologueInsn::RipRel {
                            bytes: raw.to_vec(),
                            disp_offset: disp.displacement_offset(),
                            aimed: i.ip_rel_memory_address() as usize,
                        }
                    } else {
                        PrologueInsn::Raw(raw.to_vec())
                    }
                }
                FlowControl::UnconditionalBranch
                | FlowControl::ConditionalBranch
                | FlowControl::Call => match strip_branch_prefixes(raw)? {
                    [0xEB, _] | [0xE9, _, _, _, _] => PrologueInsn::Jmp { aimed },
                    [0xE8, _, _, _, _] => PrologueInsn::Call { aimed },
                    [cc @ 0x70..=0x7f, _] | [0x0f, cc @ 0x80..=0x8f, _, _, _, _] => {
                        PrologueInsn::Jcc { cc: cc & 15, aimed }
                    }
                    _ => return None,
                },
                _ => return None,
            });
        }
        let at = address..address.checked_add(decoder.position())?;
        let mut reach = at.clone();
        for step in &steps {
            let (target, count) = match *step {
                PrologueInsn::Raw(_) => continue,
                PrologueInsn::RipRel { aimed, .. } => (aimed, 4),
                PrologueInsn::Jmp { aimed }
                | PrologueInsn::Jcc { aimed, .. }
                | PrologueInsn::Call { aimed } => {
                    if at.contains(&aimed) {
                        return None;
                    }
                    (aimed, 1)
                }
            };
            reach.start = reach.start.min(target);
            reach.end = reach.end.max(target.checked_add(count)?);
        }
        Some((decoder.position(), Self { reach, steps }))
    }

    /// Whether a moved instruction is a call: a thread inside its callee when the jump is written
    /// returns into the middle of the jump.
    pub fn calls(&self) -> bool {
        self.steps
            .iter()
            .any(|step| matches!(step, PrologueInsn::Call { .. }))
    }

    pub fn emit(&self, stub_base: usize, c: &mut Vec<u8>) -> Option<()> {
        for insn in &self.steps {
            let emit_ip = stub_base.checked_add(c.len())?;
            match insn {
                PrologueInsn::Raw(bytes) => c.extend_from_slice(bytes),
                PrologueInsn::RipRel {
                    bytes,
                    disp_offset,
                    aimed,
                } => {
                    let start = c.len();
                    c.extend_from_slice(bytes);
                    let new_next_ip = emit_ip.checked_add(bytes.len())?;
                    let new_disp = i32::try_from(*aimed as i64 - new_next_ip as i64).ok()?;
                    c[start + disp_offset..start + disp_offset + 4]
                        .copy_from_slice(&new_disp.to_le_bytes());
                }
                PrologueInsn::Jmp { aimed } => {
                    let new_next_ip = emit_ip.checked_add(5)?;
                    if let Ok(rel) = i32::try_from(*aimed as i64 - new_next_ip as i64) {
                        c.push(0xE9);
                        c.extend_from_slice(&rel.to_le_bytes());
                    } else {
                        c.extend_from_slice(&near::absolute_jump(*aimed));
                    }
                }
                PrologueInsn::Jcc { cc, aimed } => {
                    let new_next_ip = emit_ip.checked_add(6)?;
                    if let Ok(rel) = i32::try_from(*aimed as i64 - new_next_ip as i64) {
                        c.extend_from_slice(&[0x0F, 0x80 | (*cc & 0x0F)]);
                        c.extend_from_slice(&rel.to_le_bytes());
                    } else {
                        // Inverted short jcc over 14-byte absolute jump:
                        //   j!cc +14; jmp qword ptr [rip+0]; dq aimed
                        c.extend_from_slice(&[0x70 | ((*cc ^ 1) & 0x0F), 14]);
                        c.extend_from_slice(&near::absolute_jump(*aimed));
                    }
                }
                PrologueInsn::Call { aimed } => {
                    let new_next_ip = emit_ip.checked_add(5)?;
                    if let Ok(rel) = i32::try_from(*aimed as i64 - new_next_ip as i64) {
                        c.push(0xE8);
                        c.extend_from_slice(&rel.to_le_bytes());
                    } else {
                        // call qword ptr [rip + 2]; jmp short +8; dq aimed
                        c.extend_from_slice(&[0xFF, 0x15, 0x02, 0x00, 0x00, 0x00, 0xEB, 0x08]);
                        c.extend_from_slice(&(*aimed as u64).to_le_bytes());
                    }
                }
            }
        }
        Some(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn relocated(bytes: &[u8], ip: usize) -> Option<Vec<u8>> {
        let mut copy = Vec::new();
        Prologue::decode(ip, bytes)?.emit(ip + 0x100, &mut copy)?;
        Some(copy)
    }

    #[test]
    fn decodes_rip_relative_and_immediate_tail() {
        let bytes = [0xC7, 0x05, 0x7A, 0x9D, 0x87, 0x05, 5, 0, 0, 0];
        let copy = relocated(&bytes, 0x1_443C_38DC).unwrap();
        assert_eq!(copy, [0xC7, 0x05, 0x7A, 0x9C, 0x87, 0x05, 5, 0, 0, 0]);
    }

    #[test]
    fn absolute_and_indexed_sib_stay_put() {
        let gs = [0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0, 0, 0];
        let indexed = [0x4A, 0x8B, 0x04, 0xE5, 0x56, 0x34, 0x12, 0];
        assert_eq!(relocated(&gs, 0x1000).unwrap(), gs);
        assert_eq!(relocated(&indexed, 0x1000).unwrap(), indexed);
    }

    #[test]
    fn decodes_vex_rip_relative_and_branches() {
        let vmov = [0xC5, 0xF8, 0x28, 0x05, 0, 1, 0, 0];
        assert_eq!(
            relocated(&vmov, 0x2000).unwrap(),
            [0xC5, 0xF8, 0x28, 0x05, 0, 0, 0, 0]
        );
        let vfma = [0xC4, 0xE2, 0x71, 0xA9, 0x05, 0x20, 0, 0, 0];
        assert_eq!(
            relocated(&vfma, 0x3000).unwrap(),
            [0xC4, 0xE2, 0x71, 0xA9, 0x05, 0x20, 0xff, 0xff, 0xff]
        );
        let jne = [0x0F, 0x85, 0x10, 0, 0, 0];
        assert_eq!(
            relocated(&jne, 0x4000).unwrap(),
            [0x0F, 0x85, 0x10, 0xff, 0xff, 0xff]
        );
        assert!(relocated(&[0xFF, 0x15, 0x40, 0, 0, 0], 0x5000).is_none());
        assert!(relocated(&[0xF3, 0xC3], 0x6000).is_none());
    }

    #[test]
    fn only_a_moved_direct_call_counts_as_a_call() {
        let cases: &[(&str, &[u8], bool)] = &[
            ("call rel32", &[0xE8, 0x10, 0, 0, 0], true),
            ("call after sub", &[0x48, 0x83, 0xEC, 0x28, 0xE8, 0x10, 0, 0, 0], true),
            ("jmp rel32", &[0xE9, 0x10, 0, 0, 0], false),
            ("jne rel32", &[0x0F, 0x85, 0x10, 0, 0, 0], false),
            ("plain", &[0x48, 0x83, 0xEC, 0x28, 0x90], false),
        ];
        for &(name, bytes, want) in cases {
            assert_eq!(Prologue::decode(0x1000, bytes).unwrap().calls(), want, "{name}");
        }
    }

    #[test]
    fn x86_64_length_decoder_handles_vex_and_common_encodings() {
        let cases: &[(&[u8], usize)] = &[
            (&[0xc5, 0xf8, 0x77], 3),
            (&[0xc5, 0xf4, 0x58, 0xc2], 4),
            (&[0xc4, 0xe2, 0x75, 0xa8, 0x40, 0x20], 6),
            (&[0xc4, 0xe3, 0x75, 0x0f, 0xc2, 0x04], 6),
            (&[0x48, 0xb8, 1, 2, 3, 4, 5, 6, 7, 8], 10),
            (&[0x48, 0xf7, 0x00, 1, 2, 3, 4], 7),
            (&[0x48, 0xf7, 0x18], 3),
            (&[0x66, 0x0f, 0x78, 0xc0, 0x08, 0x14], 6),
            (&[0xf2, 0x0f, 0x79, 0xc1], 4),
        ];
        for &(bytes, len) in cases {
            assert_eq!(relocated(bytes, 0x1000).unwrap(), bytes);
            assert!(relocated(&bytes[..len - 1], 0x1000).is_none());
        }
    }
}
