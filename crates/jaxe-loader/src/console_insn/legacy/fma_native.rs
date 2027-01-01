//! AVX-only hosts execute register FMA through a shared Win64 bridge.
//! Decode and order the operands once. Each distinct operation gets a
//! small entry in a read-only executable table, shared across call sites.
use super::{direct_fma, fp, packed, wide};
use iced_x86::{CpuidFeature, EncodingKind, Instruction, OpKind};
use std::collections::HashMap;

const WIDE: u32 = 1 << 25;

// Four register indexes followed by the lane count and sign controls.
// The high half of the destination must be cleared on every XMM write,
// even when only the bottom float is replaced.
fn descriptor(i: &Instruction) -> Option<u32> {
    describe(i, false)
}

pub(super) fn describe(i: &Instruction, double_ok: bool) -> Option<u32> {
    let width = i.memory_size().element_size();
    if i.encoding() != EncodingKind::VEX
        || i.len() != 5
        || i.cpuid_features() != [CpuidFeature::FMA]
        || i.op_count() != 3
        || !(width == 4 || (double_ok && width == 8))
        || !(0..3).all(|n| {
            i.op_kind(n) == OpKind::Register
                && i.op_register(n).size() == i.op0_register().size()
                && i.op_register(n).number() < 16
        })
    {
        return None;
    }
    let lanes = i.memory_size().size() / width;
    if !((lanes == 1 || lanes * width == 16) && i.op0_register().is_xmm()
        || lanes * width == 32 && i.op0_register().is_ymm())
    {
        return None;
    }
    let (order, neg, sub) = fp::form(i.mnemonic(), 0)?;
    let (_, _, odd) = fp::form(i.mnemonic(), 1)?;
    let [d, b, c] = [0, 1, 2].map(|n| i.op_register(n).number() as u32);
    let (x, y, z) = match order {
        132 => (d, c, b),
        213 => (b, d, c),
        231 => (b, c, d),
        _ => return None,
    };
    Some(
        d | x << 4
            | y << 8
            | z << 12
            | (lanes as u32) << 16
            | u32::from(neg) << 20
            | u32::from(sub) << 21
            | u32::from(odd) << 22
            | u32::from(width == 8) << 23
            | if width == 4 && wide::enabled() {
                WIDE
            } else {
                0
            },
    )
}

// The caller loaded the memory operand into a preserved vector temporary.
// A nested CALL returns from the shared bridge to the restore sequence.
pub(super) fn with_restore(out: &mut Vec<u8>, op: &Instruction, restore: &[u8]) -> Option<()> {
    call_with_restore(out, describe(op, true)?, restore)
}

pub(super) fn call_with_restore(out: &mut Vec<u8>, desc: u32, restore: &[u8]) -> Option<()> {
    out.push(0xe8);
    out.extend(i32::try_from(restore.len()).ok()?.to_le_bytes());
    out.extend_from_slice(restore);
    entry(out, desc);
    Some(())
}

// A direct call enters with its original return address on the stack.
// Memory operands use the same entry after capturing their input.
pub(super) fn entry(out: &mut Vec<u8>, desc: u32) {
    out.extend([0x50, 0xb8]);
    out.extend(desc.to_le_bytes());
    out.extend([0xff, 0x25, 0, 0, 0, 0]);
    out.extend((bridge as *const () as u64).to_le_bytes());
}

// A private stack snapshot, disjoint from the shadow space for the call.
// Capture every input before updating any lane so all aliases are valid.
extern "system" fn calculate(regs: &mut [[u32; 8]; 16], op: u32) {
    if op & super::half::TAG != 0 {
        super::half::convert(regs, op);
        return;
    }
    if op & WIDE != 0 {
        super::startup::wide_call();
    }
    let get = |shift: u32| ((op >> shift) & 15) as usize;
    let (d, lanes) = (get(0), get(16));
    let (x, y, z) = (regs[get(4)], regs[get(8)], regs[get(12)]);
    let sign = (op >> 20) << 31;
    let add_sign = [(op >> 21) << 31, (op >> 22) << 31];
    let mut dst = regs[d];
    if op & (1 << 23) != 0 {
        for j in 0..lanes {
            let at = j * 2;
            let args = [&x, &y, &z].map(|v| u64::from(v[at]) | (u64::from(v[at + 1]) << 32));
            let result = fp::translated::<52, 11>(args, sign != 0, add_sign[j & 1] != 0);
            dst[at] = result as u32;
            dst[at + 1] = (result >> 32) as u32;
        }
    } else if op & WIDE != 0 && lanes >= 4 {
        for j in (0..lanes).step_by(4) {
            // SAFETY: this bridge is installed only for AVX hosts.
            unsafe { wide::four(&x[j..], &y[j..], &z[j..], &mut dst[j..], sign, add_sign) };
        }
    } else {
        for j in 0..lanes {
            dst[j] = wide::lane([x[j], y[j], z[j]], sign, add_sign[j & 1], op & WIDE != 0);
        }
    }
    if lanes * (if op & (1 << 23) != 0 { 2 } else { 1 }) < 8 {
        dst[4..].fill(0);
    }
    regs[d] = dst;
}

// Entered by a table entry that pushed the original RAX, put its
// descriptor in EAX and jumped here. The original CALL supplies the RET.
// The interrupted code owes us neither shadow space nor alignment.
// Save the complete AVX bank including the volatile high halves, and
// restore integer flags, all scratch registers and the original stack.
#[unsafe(naked)]
unsafe extern "system" fn bridge() {
    std::arch::naked_asm!(
        "pushfq", "cld", "push rcx","push rdx","push r8","push r9",
        "push r10","push r11","push rbp","mov rbp,rsp",
        "and rsp,-16", "sub rsp,544",
        "vmovups [rsp+32],ymm0",
        "vmovups [rsp+64],ymm1",
        "vmovups [rsp+96],ymm2",
        "vmovups [rsp+128],ymm3",
        "vmovups [rsp+160],ymm4",
        "vmovups [rsp+192],ymm5",
        "vmovups [rsp+224],ymm6",
        "vmovups [rsp+256],ymm7",
        "vmovups [rsp+288],ymm8",
        "vmovups [rsp+320],ymm9",
        "vmovups [rsp+352],ymm10",
        "vmovups [rsp+384],ymm11",
        "vmovups [rsp+416],ymm12",
        "vmovups [rsp+448],ymm13",
        "vmovups [rsp+480],ymm14",
        "vmovups [rsp+512],ymm15",
        "vzeroupper","lea rcx,[rsp+32]","mov edx,eax","call {calculate}",
        "vmovups ymm0,[rsp+32]",
        "vmovups ymm1,[rsp+64]",
        "vmovups ymm2,[rsp+96]",
        "vmovups ymm3,[rsp+128]",
        "vmovups ymm4,[rsp+160]",
        "vmovups ymm5,[rsp+192]",
        "vmovups ymm6,[rsp+224]",
        "vmovups ymm7,[rsp+256]",
        "vmovups ymm8,[rsp+288]",
        "vmovups ymm9,[rsp+320]",
        "vmovups ymm10,[rsp+352]",
        "vmovups ymm11,[rsp+384]",
        "vmovups ymm12,[rsp+416]",
        "vmovups ymm13,[rsp+448]",
        "vmovups ymm14,[rsp+480]",
        "vmovups ymm15,[rsp+512]",
        "mov rsp,rbp","pop rbp","pop r11","pop r10","pop r9","pop r8",
        "pop rdx","pop rcx","popfq","pop rax","ret",
        calculate=sym calculate
    )
}

// Each destination/operand tuple has one entry per published table.
// Captured memory operands use the same generator as register operands.
#[derive(Default, Debug)]
pub(super) struct Entries {
    offsets: HashMap<u32, usize>,
    pub(super) direct: usize,
}
impl Entries {
    pub(super) fn intern(&mut self, code: &mut Vec<u8>, op: u32) -> usize {
        *self.offsets.entry(op).or_insert_with(|| {
            let at = code.len();
            if op & WIDE != 0
                && direct_fma::enabled()
                && let Some(fast) = direct_fma::compile(op)
            {
                code.extend_from_slice(&fast);
                self.direct += 1;
            }
            // Slow operands branch here with their complete input state.
            entry(code, op);
            at
        })
    }
}

#[derive(Default, Debug)]
pub(super) struct Plan {
    pub(super) entries: Entries,
    code: Vec<u8>,
    sites: Vec<(usize, [u8; 5], usize)>,
}

impl Plan {
    pub(super) fn record(&mut self, at: usize, code: &[u8], ins: &Instruction) {
        let desc = if super::functions::simd() {
            describe(ins, true)
        } else {
            descriptor(ins)
        };
        let (Ok(old), Some(op)) = (code.try_into(), desc) else {
            return;
        };
        let offset = self.entries.intern(&mut self.code, op);
        self.sites.push((at, old, offset));
    }

    /// # Safety
    /// All sites belong to the same unstarted, verified image. A separate
    /// decode and comparison preceded recording, and patch checks again.
    pub(super) unsafe fn install(&self) -> (usize, usize) {
        let Some(&(near, _, _)) = self.sites.first() else {
            return (0, 0);
        };
        // SAFETY: publish only complete entries, before any caller runs.
        let Some(page) = (unsafe { packed::publish(near, &self.code) }) else {
            return (0, self.sites.len());
        };
        let mut installed = 0;
        let mut before = [0u8; 4096];
        let mut after = [0u8; 4096];
        for group in self.sites.chunk_by(|a, b| same_page(a.0, b.0)) {
            let at = group[0].0;
            let len = group[group.len() - 1].0 - at + 5;
            // Keep a page-crossing instruction separate. An isolated
            // operation already has all five original bytes recorded.
            if group.len() == 1 {
                before[..5].copy_from_slice(&group[0].1);
            } else if super::read_checked(at as u64, &mut before[..len]).is_none() {
                continue;
            }
            let Some(changes) = prepare_calls(page, group, &before[..len], &mut after[..len])
            else {
                continue;
            };
            // SAFETY: compare the full original span again. The only bytes
            // that differ are complete, verified five-byte instructions.
            // One protection change and cache flush serve the whole group.
            if changes > 0 && unsafe { crate::patch(at, &before[..len], &after[..len]) }.is_ok() {
                installed += changes;
            }
        }
        (installed, self.sites.len() - installed)
    }
}

fn same_page(a: usize, b: usize) -> bool {
    a + 5 <= b && a / 4096 == (b + 4) / 4096
}

fn prepare_calls(
    table: usize,
    group: &[(usize, [u8; 5], usize)],
    before: &[u8],
    after: &mut [u8],
) -> Option<usize> {
    let start = group.first()?.0;
    after.copy_from_slice(before);
    let mut changes = 0;
    for &(at, old, target_offset) in group {
        let offset = at.checked_sub(start)?;
        let slot = after.get_mut(offset..offset + 5)?;
        if slot != old {
            continue;
        }
        let dst = table.checked_add(target_offset)?;
        let Ok(disp) = i32::try_from(dst as i64 - (at + 5) as i64) else {
            continue;
        };
        slot[0] = 0xe8;
        slot[1..].copy_from_slice(&disp.to_le_bytes());
        changes += 1;
    }
    Some(changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batching_preserves_gaps_changed_operands_and_other_pages() {
        assert!(same_page(4096, 8187));
        assert!(!same_page(4096, 8188));
        assert!(!same_page(4092, 4097));
        assert!(!same_page(4100, 4096));
        let op = [0xc4, 0xe2, 0x71, 0xb9, 0xc2];
        let mut before = [0x90; 32];
        for i in [0, 11, 27] {
            before[i..i + 5].copy_from_slice(&op);
        }
        before[15] ^= 1;
        let mut after = [0; 32];
        let group = [(4096, op, 16), (4107, op, 142), (4123, op, 16)];
        assert_eq!(prepare_calls(8192, &group, &before, &mut after), Some(2));
        assert_eq!(&after[5..27], &before[5..27]);
        for offset in [0, 27] {
            let mut d = iced_x86::Decoder::with_ip(
                64,
                &after[offset..],
                4096 + offset as u64,
                iced_x86::DecoderOptions::NONE,
            );
            let i = d.decode();
            assert!(i.is_call_near());
            assert_eq!(i.near_branch_target(), 8208);
        }
        assert_eq!(
            prepare_calls(1usize << 34, &group, &before, &mut after),
            Some(0)
        );
        assert_eq!(after, before);
    }

    #[test]
    fn descriptor_rejects_memory_double_precision_and_unsupported_shapes() {
        let decode = |bytes: &[u8]| {
            iced_x86::Decoder::new(64, bytes, iced_x86::DecoderOptions::NONE).decode()
        };
        let op = decode(&[0xc4, 0xe2, 0x71, 0xb9, 0xc2]);
        assert!(descriptor(&op).is_some());
        for bytes in [
            [0xc4, 0xe2, 0x71, 0xb9, 0x02],
            [0xc4, 0xe2, 0xf1, 0xb9, 0xc2],
            [0xc4, 0xe2, 0x75, 0x29, 0xc2],
        ] {
            assert_eq!(descriptor(&decode(&bytes)), None);
        }
    }
}
