#!/usr/bin/env python3
# make_pass190_spv.py <pass190.spvasm> <out.spvasm> <t> [--lean=P] [--decisive=Q]
#
# A variant of AMD's ML frame interpolation compositor mlfi_{4k,8k}_pass190, on the SPIR-V that
# amd_fidelityfx_framegeneration_vk.dll 4.0.2 carries (spirv-dis text; same SSA ids in 4k and 8k).
#
#   pass190 blends, with per-pixel network weights h0..h4 (%140[0..4]):
#     h0 * %541  = mix(rgb0(p - s0), rgb1(p - s1), v1)    v1: 1->0.5 splat valid
#     h1 * %545  = mix(rgb1(p - s1), rgb0(p - s0), v0)    v0: 0->0.5 splat valid
#     h2 * %527  = rgb0(p + f0)
#     h3 * %537  = rgb1(p + f1)
#     h4/2 * (rgb0(p) + rgb1(p))                          (%572 + %577)
#   s0 %450, s1 %481: splatted flows; f0 %489, f1 %495: network flows to frame 0 / frame 1.
#
# Frame-0 flows scaled by 2t, frame-1 flows by 2(1-t); pairs (h1:h0) and (h2:h3) tilted
# (1-t)^P : t^P keeping their sum, then sharpened A^Q : B^Q; the h4 term weighted 2a0:2a1.
# At t = 1/2, P = 1, Q = 1 this is the original. Every edit checks its exact anchor line.
import re
import struct
import sys


def f32(x):
    return "%.9g" % struct.unpack("<f", struct.pack("<f", x))[0]


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    lean = next((float(a[7:]) for a in sys.argv if a.startswith("--lean=")), 1.0)
    decisive = next((int(a[11:]) for a in sys.argv if a.startswith("--decisive=")), 1)
    src, dst, t = args[0], args[1], float(args[2])
    a0, a1 = (1 - t) ** lean, t ** lean
    consts = {"k0": 2 * t, "k1": 2 * (1 - t), "w0": a0, "w1": a1,
              "guard": 1e-6 if lean == 1 else 1e-6 * min(a0, a1),
              "m0": 2 * a0 / (a0 + a1), "m1": 2 * a1 / (a0 + a1), "dguard": 1e-20}
    lines = open(src, encoding="utf-8").read().split("\n")
    idx = {}
    for i, l in enumerate(lines):
        m = re.match(r"^\s*(%\w+) = ", l)
        if m:
            idx[m.group(1)] = i
    ins = {}

    def expect(name, text):
        i = idx[name]
        got = re.sub(r"\s+", " ", lines[i].strip())
        if got != f"{name} = {text}":
            sys.exit(f"anchor mismatch at {name}: {got!r} != {text!r}")
        return i

    def sub(name, text, new_text, before=()):
        i = expect(name, text)
        lines[i] = f"  {name} = {new_text}"
        ins.setdefault(i, []).extend(before)

    fn = expect("%mlfi_4k_pass190" if "%mlfi_4k_pass190" in idx else "%mlfi_8k_pass190", "OpFunction %void None %113")
    ins.setdefault(fn, []).extend(f"  %mfg_c_{k} = OpConstant %float {f32(v)}" for k, v in consts.items())

    # flows
    for nm, op, flow, k, tag in (("%498", "OpFSub", "%481", "k1", "s1"), ("%510", "OpFSub", "%450", "k0", "s0"),
                                 ("%520", "OpFAdd", "%489", "k0", "f0"), ("%530", "OpFAdd", "%495", "k1", "f1")):
        sub(nm, f"{op} %v2float %162 {flow}", f"{op} %v2float %162 %mfg_{tag}",
            [f"  %mfg_{tag} = OpVectorTimesScalar %v2float {flow} %mfg_c_{k}"])

    # weights, loaded up front after %549 and tilted
    after = expect("%549", "OpFConvert %float %548") + 1
    pre = []
    for k in range(4):
        pre += [f"  %mfg_h{k}p = OpAccessChain %_ptr_Function_half %140 %int_{k}",
                f"  %mfg_h{k}v = OpLoad %half %mfg_h{k}p",
                f"  %mfg_h{k} = OpFConvert %float %mfg_h{k}v"]

    def tilt(a, b, tag):   # a: rgb0 side, b: rgb1 side
        x = "x" if decisive > 1 else ""
        out = [f"  %mfg_{tag}s = OpFAdd %float {a} {b}",
               f"  %mfg_{tag}a = OpFMul %float {a} %mfg_c_w0",
               f"  %mfg_{tag}b = OpFMul %float {b} %mfg_c_w1",
               f"  %mfg_{tag}n = OpFAdd %float %mfg_{tag}a %mfg_{tag}b",
               f"  %mfg_{tag}m = OpExtInst %float %1 FMax %mfg_{tag}n %mfg_c_guard",
               f"  %mfg_{tag}r = OpFDiv %float %mfg_{tag}s %mfg_{tag}m",
               f"  %mfg_{tag}A{x} = OpFMul %float %mfg_{tag}a %mfg_{tag}r",
               f"  %mfg_{tag}B{x} = OpFMul %float %mfg_{tag}b %mfg_{tag}r"]
        if decisive == 1:
            return out
        for side in "AB":
            prev = f"%mfg_{tag}{side}x"
            for j in range(1, decisive):
                out.append(f"  %mfg_{tag}{side}p{j} = OpFMul %float {prev} %mfg_{tag}{side}x")
                prev = f"%mfg_{tag}{side}p{j}"
            out.append(f"  %mfg_{tag}{side}q = OpCopyObject %float {prev}")
        return out + [f"  %mfg_{tag}d = OpFAdd %float %mfg_{tag}Aq %mfg_{tag}Bq",
                      f"  %mfg_{tag}dm = OpExtInst %float %1 FMax %mfg_{tag}d %mfg_c_dguard",
                      f"  %mfg_{tag}k = OpFDiv %float %mfg_{tag}s %mfg_{tag}dm",
                      f"  %mfg_{tag}A = OpFMul %float %mfg_{tag}Aq %mfg_{tag}k",
                      f"  %mfg_{tag}B = OpFMul %float %mfg_{tag}Bq %mfg_{tag}k"]

    ins.setdefault(after, []).extend(pre + tilt("%mfg_h1", "%mfg_h0", "p") + tilt("%mfg_h2", "%mfg_h3", "q"))
    for nm, vec, old, new in (("%553", "%541", "%552", "%mfg_pB"), ("%557", "%545", "%556", "%mfg_pA"),
                              ("%562", "%527", "%561", "%mfg_qA"), ("%567", "%537", "%566", "%mfg_qB")):
        sub(nm, f"OpVectorTimesScalar %v3float {vec} {old}", f"OpVectorTimesScalar %v3float {vec} {new}")
    # average term: h4/2 * (m0 rgb0(p) + m1 rgb1(p))
    for nm, vec, k in (("%572", "%571", "m0"), ("%577", "%576", "m1")):
        sub(nm, f"OpVectorTimesScalar %v3float {vec} %549", f"OpVectorTimesScalar %v3float {vec} %mfg_{nm[1:]}",
            [f"  %mfg_{nm[1:]} = OpFMul %float %549 %mfg_c_{k}"])

    out = []
    for i, l in enumerate(lines):
        out += ins.get(i, [])
        out.append(l)
    open(dst, "w", encoding="utf-8", newline="\n").write("\n".join(out))


if __name__ == "__main__":
    main()
