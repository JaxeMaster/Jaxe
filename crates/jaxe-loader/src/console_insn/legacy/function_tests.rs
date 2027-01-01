//! Run these only in the isolated Windows test image. The unmodified
//! assembly leaf is the independent native reference.
use super::super::bmi;
use super::super::tests::ALL;
use super::*;

type Probe = unsafe extern "system" fn(*const u64, *mut u64);
const N: usize = 31;
const FLAGS: [u64; N] = [
    0x8d5, 0x8d5, 0x8d5, 0x8d5, 0x8d5, 0x8d5, 0x8d5, 0x8d5, 0x8d5, 0x8d5, 0x8c1, 0x8c1, 0x841,
    0x841, 0x8c1, 0x8c1, 0x8c1, 0x8c1, 0x8c1, 0x8c1, 0x8c1, 0x8c1, 0x41, 0x41, 0x41, 0x41, 0x8d5,
    0x8d5, 0x8d5, 0x8d5, 0x8d5,
];

macro_rules! sample {
    ($operation:literal) => {
        concat!(
            "mov rax,[r12]\nmov rcx,r13\nmov rdx,-1\nmov r8,-1\nmov r9,r13\nmov r10,-1\n",
            "cmp rax,rcx\n",
            $operation,
            "\n",
            "mov [r14],rax\nmov [r14+8],rcx\nmov [r14+16],rdx\n",
            "mov [r14+24],r8\nmov [r14+32],r9\nmov [r14+40],r10\n",
            "pushfq\npop qword ptr [r14+48]\nadd r14,56"
        )
    };
}

// Capture scratch registers, non-destination inputs, results and the
// defined status bits before the next instruction can change them.
#[unsafe(naked)]
unsafe extern "system" fn probe(_input: *const u64, _output: *mut u64) {
    std::arch::naked_asm!(
        "push r12",
        "push r13",
        "push r14",
        "mov r12,rcx",
        "mov r13,[r12+8]",
        "mov r14,rdx",
        "mov r11d,3",
        sample!("shrx rdx,rax,rcx"),
        sample!("shrx rcx,rax,rcx"),
        sample!("shrx rax,rax,rcx"),
        sample!("shrx r9d,eax,ecx"),
        sample!("shlx ecx,eax,ecx"),
        sample!("shlx r10,rax,rcx"),
        sample!("sarx edx,eax,ecx"),
        sample!("sarx r8,rax,rcx"),
        sample!("rorx rdx,rax,63"),
        sample!("rorx eax,eax,32"),
        sample!("bzhi eax,eax,ecx"),
        sample!("bzhi rcx,rax,rcx"),
        sample!("bextr ecx,eax,ecx"),
        sample!("bextr rdx,rax,rcx"),
        sample!("andn ecx,eax,ecx"),
        sample!("andn rax,rax,rcx"),
        sample!("blsi eax,eax"),
        sample!("blsi r10,rax"),
        sample!("blsr edx,eax"),
        sample!("blsr rcx,rax"),
        sample!("blsmsk r8d,eax"),
        sample!("blsmsk r9,rax"),
        sample!("tzcnt r9d,eax"),
        sample!("tzcnt rdx,rax"),
        sample!("lzcnt r8d,eax"),
        sample!("lzcnt rax,rax"),
        sample!("lzcnt ecx,eax; sub edx,ecx"),
        sample!("shlx r9,[r12],r9; mov r10d,0x303"),
        sample!("shlx rax,[r12],rcx; mov r8,rdx"),
        sample!("shlx rcx,[r12],r13; or r10,rcx"),
        sample!("shlx r10,[r12],r13; add r9d,r11d"),
        "pop r14",
        "pop r13",
        "pop r12",
        "ret",
        ".fill 32,1,0x90"
    )
}

fn body(start: u64) -> Vec<u8> {
    let mut buf = Vec::new();
    for _ in 0..1024 {
        let mut bytes = [0; 15];
        read_checked(start + buf.len() as u64, &mut bytes).unwrap();
        let i = Decoder::new(64, &bytes, DecoderOptions::NONE).decode();
        assert!(!i.is_invalid());
        buf.extend_from_slice(&bytes[..i.len()]);
        if i.mnemonic() == Mnemonic::Ret {
            return buf;
        }
    }
    panic!("missing probe return");
}

pub(in crate::console_insn::legacy) fn verify(base: usize, image: &crate::LoadedImage) {
    verify_gaps(base, image);
    if loading() && std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("lzcnt")
    {
        verify_loading(base, image);
    }
    let before = body(probe as *const () as u64);
    let after = marker_copy(&before);
    let at = image.base() + (probe as *const () as usize - base);
    let mut live = vec![0; before.len()];
    read_checked(at as u64, &mut live).unwrap();
    assert_eq!(live, after);
    // SAFETY: private mapped probe, no other users. Pairing is safe for its linear body.
    assert_eq!(unsafe { install_probe(at, &before, &after) }, [22, 5, 4, 0]);
    if !(std::is_x86_feature_detected!("bmi1")
        && std::is_x86_feature_detected!("bmi2")
        && std::is_x86_feature_detected!("lzcnt"))
    {
        return;
    }
    let run = |op: Probe, input: &[u64; 2]| {
        let mut output = [[0u64; 7]; N];
        // SAFETY: read two words, write exactly seven words per sample.
        unsafe { op(input.as_ptr(), output.as_mut_ptr().cast()) };
        for (row, mask) in output.iter_mut().zip(FLAGS) {
            row[6] &= mask;
        }
        output
    };
    let traps = bmi::HANDLED.load(std::sync::atomic::Ordering::Relaxed);
    // SAFETY: same ABI as the original leaf, fully translated.
    let translated: Probe = unsafe { std::mem::transmute(at) };
    let mut seed = 0x5ab96f10212bacdeu64;
    for n in 0..2048 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let x = match n % 8 {
            0 => 0,
            1 => u64::MAX,
            2 => 1,
            3 => 1 << 31,
            4 => 1 << 63,
            _ => seed,
        };
        let count = match n / 256 {
            0 => 0,
            1 => 1,
            2 => 31,
            3 => 32,
            4 => 63,
            5 => 64,
            6 => 255,
            _ => seed.rotate_left(21),
        };
        let input = [x, count << 8 | (n % 256)];
        let reference = run(probe, &input);
        let actual = run(translated, &input);
        for i in 0..N {
            assert_eq!(actual[i], reference[i], "operation {i}, input {input:x?}");
        }
    }
    assert_eq!(
        bmi::HANDLED.load(std::sync::atomic::Ordering::Relaxed),
        traps
    );
    eprintln!(
        "{} integer comparisons with native flags and scratch registers",
        N * 2048
    );
}

// Narrow instruction pairs, overlapping operands and a high source
// register. Write the entire YMM after the XMM broadcast to check that
// the upper half is cleared. Keep Win64's nonvolatile XMM8 intact.
#[unsafe(naked)]
unsafe extern "system" fn loading_probe(_input: *const u64, _output: *mut u64) {
    std::arch::naked_asm!(
        "sub rsp,24",
        "vmovups [rsp],xmm8",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vmovups ymm8,[rcx+32]",
        "mov eax,[rcx]",
        "lzcnt eax,eax",
        "xor al,31",
        "mov [rdx],rax",
        "pushfq",
        "pop qword ptr [rdx+8]",
        "vpaddd ymm3,ymm1,ymm2",
        "vpaddd ymm1,ymm3,ymm0",
        "vmovups [rdx+32],ymm3",
        "vmovups [rdx+64],ymm1",
        "vpaddq ymm2,ymm1,ymm2",
        "add rax,-4",
        "mov [rdx+16],rax",
        "pushfq",
        "pop qword ptr [rdx+24]",
        "vmovups [rdx+96],ymm2",
        "vpsubd ymm4,ymm2,ymm8",
        "vmovups [rdx+128],ymm4",
        "{{vex3}} vpcmpeqd ymm4,ymm0,ymm8",
        "vmovups [rdx+160],ymm4",
        "vpshufb ymm3,ymm0,ymm3",
        "vmovups [rdx+192],ymm3",
        "vpsrlq ymm2,ymm2,33",
        "vmovups [rdx+224],ymm2",
        "vpbroadcastb xmm0,xmm0",
        "vmovups [rdx+256],ymm0",
        "vpbroadcastb ymm3,xmm2",
        "vmovups [rdx+288],ymm3",
        "vmovups [rdx+320],ymm8",
        "vmovups xmm8,[rsp]",
        "vzeroupper",
        "add rsp,24",
        "ret",
        ".fill 64,1,0x90"
    )
}

fn verify_loading(base: usize, image: &crate::LoadedImage) {
    let ip = loading_probe as *const () as usize;
    let before = body(ip as u64);
    let at = image.base() + (ip - base);
    let after = marker_copy(&before);
    let mut live = vec![0; after.len()];
    read_checked(at as u64, &mut live).unwrap();
    assert_eq!(live, after);
    // SAFETY: private mapped probe with no interior entries.
    assert_eq!(unsafe { install_probe(at, &before, &after) }, [0, 1, 0, 0]);
    read_checked(at as u64, &mut live).unwrap();
    let mut calls = 0;
    for i in Decoder::new(64, &live, DecoderOptions::NONE) {
        assert!(!i.is_invalid() && i.mnemonic() != Mnemonic::Ud2);
        assert!(!i.cpuid_features().contains(&CpuidFeature::AVX2), "{i:?}");
        calls += usize::from(i.is_call_near());
    }
    assert_eq!(calls, 9);
    // SAFETY: the translated copy retains the original Windows ABI.
    let translated: Probe = unsafe { std::mem::transmute(at) };
    let run = |op: Probe, input: &[u64; 12]| {
        let mut output = [0u64; 44];
        // SAFETY: three full YMM inputs, exactly 352 bytes of output.
        unsafe { op(input.as_ptr(), output.as_mut_ptr()) };
        output[1] &= 0x8c5;
        output[3] &= 0x8d5;
        output
    };
    let mut seed = 31u64;
    for n in 0..512 {
        let mut input = std::array::from_fn(|_| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            seed
        });
        if n == 0 {
            input.fill(0);
        }
        if n == 1 {
            input.fill(u64::MAX);
        }
        if n % 3 == 0 {
            input[7] = input[3];
        }
        assert_eq!(
            run(translated, &input),
            run(loading_probe, &input),
            "loading case {n}"
        );
    }
    eprintln!("512 loading comparisons with native lanes, pair results and flags");
}

/// # Safety
/// Caller owns a complete, unstarted test leaf with no interior entries.
pub(in crate::console_insn::legacy) unsafe fn install_probe(
    at: usize,
    code: &[u8],
    expected: &[u8],
) -> [usize; 4] {
    let sites: Vec<_> = Decoder::new(64, code, DecoderOptions::NONE)
        .into_iter()
        .map(|i| i.ip() as u32)
        .collect();
    let mut stats = Stats::default();
    // SAFETY: as required by the caller above.
    unsafe { translate(at, 0, code, expected, 0, &sites, true, ALL, &mut stats) };
    // SAFETY: same private test mapping as above.
    unsafe { stats.finish_fma() };
    [stats.register, stats.count, stats.memory, stats.skipped]
}

// Branch around the first return, matching a missed leaf shape. Exercise
// real CALLs through the new queue in the private Windows mapping.
#[unsafe(naked)]
unsafe extern "system" fn gap_probe(_data: *const u64, _out: *mut u64) {
    std::arch::naked_asm!(
        "mov r8,[rcx]",
        "mov r9,[rcx+8]",
        "test r8,r8",
        "jnz 2f",
        "mov [rdx],r8",
        "ret",
        "2:",
        "shlx r8,r8,r9",
        "mov [rdx],r8",
        "bextr r9,r8,r9",
        "mov [rdx+8],r9",
        "andn r8,r8,[rcx+16]",
        "mov [rdx+16],r8",
        "rorx r10,qword ptr [rcx+8],19",
        "mov [rdx+24],r10",
        "vpbroadcastb ymm0,byte ptr [rcx+7]",
        "vmovups [rdx+32],ymm0",
        "vmovups xmm1,[rcx+16]",
        "vcvtph2ps ymm1,xmm1",
        "vmovups [rdx+64],ymm1",
        "vmovups ymm2,[rcx+32]",
        "vfmadd231ps ymm2,ymm2,ymm2",
        "vmovups [rdx+96],ymm2",
        "vzeroupper",
        "ret"
    )
}

fn verify_gaps(base: usize, image: &crate::LoadedImage) {
    if !gaps::enabled()
        || !std::is_x86_feature_detected!("bmi1")
        || !std::is_x86_feature_detected!("bmi2")
        || !std::is_x86_feature_detected!("f16c")
        || !std::is_x86_feature_detected!("fma")
        || !std::is_x86_feature_detected!("avx2")
    {
        return;
    }
    let ptr = gap_probe as *const () as usize;
    let at = image.base() + (ptr - base);
    let mut before = Vec::new();
    let mut rets = 0;
    for _ in 0..64 {
        let mut bytes = [0; 15];
        read_checked((ptr + before.len()) as u64, &mut bytes).unwrap();
        let i = Decoder::new(64, &bytes, DecoderOptions::NONE).decode();
        assert!(!i.is_invalid());
        before.extend_from_slice(&bytes[..i.len()]);
        if i.code() == Retnq {
            rets += 1;
            if rets == 2 {
                break;
            }
        }
    }
    assert_eq!(rets, 2);
    let mut mapped = vec![0; before.len()];
    read_checked(at as u64, &mut mapped).unwrap();
    assert_eq!(mapped, before);
    let ops = gaps::reachable(&before, &mut iced_x86::InstructionInfoFactory::new()).unwrap();
    let mut stats = Stats::default();
    for i in &ops {
        let bytes = &before[i.ip() as usize..i.next_ip() as usize];
        gaps::queue(&mut stats, i, at + i.ip() as usize, bytes, bytes, ALL);
    }
    // SAFETY: this test is the only owner of the verified executable copy.
    unsafe { stats.finish_fma() };
    assert_eq!(
        (
            stats.memory_ops,
            stats.half_registers,
            stats.fused_registers,
            stats.skipped
        ),
        (5, 1, 1, 0)
    );
    // SAFETY: same ABI as gap_probe and only complete instructions were replaced.
    let copy: Probe = unsafe { std::mem::transmute(at) };
    let mut seed = 0x9fe212934u64;
    let traps = super::super::HANDLED.load(std::sync::atomic::Ordering::Relaxed);
    let bmi_traps = bmi::HANDLED.load(std::sync::atomic::Ordering::Relaxed);
    for n in 0..4096u64 {
        let mut input = [0u64; 8];
        for v in &mut input {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            *v = seed;
        }
        if n == 0 {
            input[0] = 0;
        }
        input[1] = ((n & 63) << 8) | (n >> 6);
        let mut actual = [0u64; 16];
        let mut reference = actual;
        // SAFETY: native feature checks above, exact input and output extents.
        unsafe {
            gap_probe(input.as_ptr(), reference.as_mut_ptr());
            copy(input.as_ptr(), actual.as_mut_ptr());
        }
        assert_eq!(actual, reference, "gap case {n}");
    }
    assert_eq!(
        traps,
        super::super::HANDLED.load(std::sync::atomic::Ordering::Relaxed)
    );
    assert_eq!(
        bmi_traps,
        bmi::HANDLED.load(std::sync::atomic::Ordering::Relaxed)
    );
    eprintln!("4096 gap differential cases passed without fallback");
}

fn marker_copy(before: &[u8]) -> Vec<u8> {
    let mut copy = before.to_vec();
    for ins in Decoder::new(64, before, DecoderOptions::NONE) {
        if matches!(ins.mnemonic(), Mnemonic::Lzcnt | Mnemonic::Tzcnt) {
            let j = ins.ip() as usize;
            copy[j..j + 2].copy_from_slice(&[0x0f, 0x0b]);
        }
    }
    copy
}

#[test]
fn intro_leaf_requires_exact_prepared_broadcasts() {
    let code = [0xc4, 0xe2, 0x79, 0x18, 0xc1, 0xc3];
    let op = Decoder::new(64, &code, DecoderOptions::NONE).decode();
    let mut prepared = code;
    let new = super::super::native::replacement(&op, &code[..5]).unwrap();
    prepared[..5].copy_from_slice(&new[..5]);
    assert!(prepared_broadcasts(&code, &prepared));
    for n in 0..prepared.len() {
        let mut changed = prepared;
        changed[n] ^= 1;
        assert!(!prepared_broadcasts(&code, &changed));
    }
    assert!(!prepared_broadcasts(&code, &prepared[..5]));
}

#[test]
fn rejects_changed_bytes_stack_operands_and_interior_entries() {
    let tls = [0x65, 0x48, 0x8b, 0x14, 0x25, 0x58, 0, 0, 0];
    let mut call = [0xe8, 0x50, 0, 0, 0, 0x0f, 0x1f, 0x40, 0];
    assert!(same_function(&tls, &tls, &call));
    call[8] = 1;
    assert!(!same_function(&tls, &tls, &call));
    let decode = |b: &[u8]| Decoder::new(64, b, DecoderOptions::NONE).decode();
    let mut shift = decode(&[0xc4, 0xe2, 0xf3, 0xf7, 0xd0]);
    assert!(integer::lower(&shift, ALL).is_some());
    assert!(integer::lower(&shift, Missing::default()).is_none());
    for idx in 0..3 {
        let mut nope = shift;
        nope.set_op_register(idx, Register::RSP);
        assert!(integer::lower(&nope, ALL).is_none());
    }
    shift.set_op1_kind(OpKind::Memory);
    assert!(integer::lower(&shift, ALL).is_none());
    let code = [0xeb, 4, 0xf3, 0x0f, 0xbd, 0xc8, 0x29, 0xca, 0xc3];
    let mut stats = Stats::default();
    let mut buffer = marker_copy(&code);
    let expected = buffer.clone();
    // SAFETY: private buffer, branch to the successor must reject pairing.
    unsafe {
        translate(
            buffer.as_mut_ptr() as usize,
            0,
            &code,
            &expected,
            0,
            &[2],
            true,
            ALL,
            &mut stats,
        )
    };
    assert_eq!(buffer, expected);
    assert_eq!(stats.count, 0);
}

pub(in crate::console_insn::legacy) unsafe fn install_loading_pair(
    at: usize,
    rva: u32,
    code: &[u8],
    expected: &[u8],
) {
    let mut stats = Stats::default();
    let second = Decoder::new(64, code, DecoderOptions::NONE).decode().len() as u32;
    // SAFETY: checked, unstarted test mapping with no interior entries.
    unsafe {
        translate(
            at,
            rva,
            code,
            expected,
            0,
            &[rva, rva + second],
            false,
            ALL,
            &mut stats,
        )
    };
    // SAFETY: this test owns the unstarted copy through installation.
    unsafe { stats.finish_fma() };
    assert_eq!(stats.vector + stats.count + stats.memory_ops, 1);
    assert_eq!(stats.skipped, 0);
}

#[test]
fn short_compare_keeps_incoming_branch_and_declines_changed_neighbor() {
    let decoded = |b: &[u8]| {
        Decoder::new(64, b, DecoderOptions::NONE)
            .into_iter()
            .collect::<Vec<_>>()
    };
    let code = [0x31, 0xc9, 0xc5, 0xd5, 0x76, 0xed, 0xc3];
    let ops = decoded(&code);
    let check =
        |bytes: &[u8], floor| operand_pairs::lower(0x4d9fedc, &ops, 1, &code, bytes, floor, ALL);
    assert_eq!(check(&code, 0).unwrap().0, 0..6);
    let mut changed = code;
    changed[1] = 0xd2;
    assert!(check(&changed, 0).is_none());
    assert!(check(&code, 1).is_none());
    for (offset, accepted) in [(2, false), (6, true)] {
        let mut block = vec![0x75, offset];
        block.extend(code);
        assert_eq!(
            operand_pairs::lower(0x4d9fedc, &decoded(&block), 2, &block, &block, 0, ALL).is_some(),
            accepted
        );
    }
    let mixer = [
        0x48, 0x83, 0xf9, 5, 0x77, 0x11, 0xc5, 0xfa, 0x10, 0x02, 0xc5, 0xfa, 0x10, 0x4a, 4, 0xc4,
        0xe2, 0x79, 0xa9, 0x4c, 0x8c, 0x20,
    ];
    assert!(bounded_mix(&decoded(&mixer), 4));
    let mut alternate = vec![0x75, 15];
    alternate.extend(mixer);
    assert!(!bounded_mix(&decoded(&alternate), 5));
}
