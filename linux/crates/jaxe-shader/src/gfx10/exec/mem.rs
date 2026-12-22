use super::num::{self, f16_to_f32, f32_to_f16};
use super::{APPROX, Machine, OPAQUE, PCREL, Trap, Val, address, into_half, plain, regs};
use crate::gfx10::fields::{data_dwords, ds_pair};
use crate::gfx10::sp3::BUFFER_FORMATS;
use crate::gfx10::{Fields, Instruction, NULL, Operand};

fn extend(value: u32, bytes: usize, signed: bool) -> u32 {
    match (signed, bytes) {
        (true, 1) => value as u8 as i8 as i32 as u32,
        (true, _) => value as u16 as i16 as i32 as u32,
        _ => value,
    }
}

fn narrow_bytes(name: &str) -> Option<(usize, bool)> {
    let signed = name.contains("_sbyte") || name.contains("_sshort") || name.contains("_i8") || name.contains("_i16");
    if name.contains("byte") || name.contains("_b8") || name.contains("_u8") || name.contains("_i8") {
        Some((1, signed))
    } else if name.contains("short") || name.contains("_b16") || name.contains("_u16") || name.contains("_i16") {
        Some((2, signed))
    } else {
        None
    }
}

fn components(name: &str) -> usize {
    if name.ends_with("_xyzw") {
        4
    } else if name.ends_with("_xyz") {
        3
    } else if name.ends_with("_xy") {
        2
    } else {
        1
    }
}

fn atomic(name: &str, old: u64, x: u64, cmp: u64, wide: bool) -> Option<u64> {
    let op = name.rsplit("atomic_").next()?.trim_end_matches("_x2");
    let op = op.trim_end_matches("_rtn");
    let sx = |v: u64| if wide { v as i64 } else { i64::from(v as u32 as i32) };
    let mask = if wide { u64::MAX } else { 0xFFFF_FFFF };
    let float = |pick: fn(f64, f64) -> f64| {
        if wide {
            pick(f64::from_bits(old), f64::from_bits(x)).to_bits()
        } else {
            u64::from((pick(f64::from(f32::from_bits(old as u32)), f64::from(f32::from_bits(x as u32))) as f32).to_bits())
        }
    };
    Some(
        match op {
            "swap" => x,
            "fmin" | "fmax" if !wide => {
                let pick = if op == "fmin" { num::min32 } else { num::max32 };
                let (a, b) = (f32::from_bits(num::flush32(old as u32)), f32::from_bits(num::flush32(x as u32)));
                u64::from(num::flushed(pick(a, b)).to_bits())
            }
            "fmin" => float(|old, x| if x < old || old.is_nan() { x } else { old }),
            "fmax" => float(|old, x| if x > old || old.is_nan() { x } else { old }),
            "fadd" => float(|old, x| old + x),
            "cmpswap" => {
                if old == cmp {
                    x
                } else {
                    old
                }
            }
            "add" => old.wrapping_add(x),
            "sub" => old.wrapping_sub(x),
            "smin" => {
                if sx(x) < sx(old) {
                    x
                } else {
                    old
                }
            }
            "umin" => old.min(x),
            "smax" => {
                if sx(x) > sx(old) {
                    x
                } else {
                    old
                }
            }
            "umax" => old.max(x),
            "and" => old & x,
            "or" => old | x,
            "xor" => old ^ x,
            "inc" => {
                if old >= x {
                    0
                } else {
                    old + 1
                }
            }
            "dec" => {
                if old == 0 || old > x {
                    x
                } else {
                    old - 1
                }
            }
            _ => return None,
        } & mask,
    )
}

#[derive(Clone, Copy)]
struct Format {
    widths: [u32; 4],
    kind: u8,
}

impl Format {
    fn one(self) -> u32 {
        if matches!(self.kind, 4 | 5) { 1 } else { 1f32.to_bits() }
    }
}

fn format(fmt: u32) -> Option<Format> {
    let (bits, kind) = BUFFER_FORMATS.get(fmt as usize)?.rsplit_once('_')?;
    let kind = ["UNORM", "SNORM", "USCALED", "SSCALED", "UINT", "SINT", "FLOAT"].iter().position(|&k| k == kind)?;
    let mut widths = [0; 4];
    for (width, token) in widths.iter_mut().zip(bits.rsplit('_')) {
        *width = token.parse().ok()?;
    }
    Some(Format { widths, kind: kind as u8 })
}

fn small_float(bits: u32, mantissa: u32) -> f32 {
    let e = bits >> mantissa & 0x1F;
    let m = bits & ((1 << mantissa) - 1);
    let half = (e << 10 | m << (10 - mantissa)) as u16;
    f16_to_f32(half)
}

fn decode_channel(raw: u32, width: u32, kind: u8) -> (u32, u8) {
    let signed = if width >= 32 { raw as i32 } else { ((raw << (32 - width)) as i32) >> (32 - width) };
    match kind {
        0 => {
            let max = if width >= 32 { u32::MAX } else { (1 << width) - 1 };
            ((raw as f32 / max as f32).to_bits(), APPROX)
        }
        1 => {
            let max = (1u32 << (width - 1)) - 1;
            ((signed as f32 / max as f32).max(-1.0).to_bits(), APPROX)
        }
        2 => ((raw as f32).to_bits(), 0),
        3 => ((signed as f32).to_bits(), 0),
        4 => (raw, 0),
        5 => (signed as u32, 0),
        _ => match width {
            32 => (raw, 0),
            16 => (f16_to_f32(raw as u16).to_bits(), 0),
            11 => (small_float(raw, 6).to_bits(), 0),
            10 => (small_float(raw, 5).to_bits(), 0),
            _ => (0, OPAQUE),
        },
    }
}

fn encode_channel(value: u32, width: u32, kind: u8) -> (u32, u8) {
    let f = f32::from_bits(value);
    let mask = if width >= 32 { u32::MAX } else { (1 << width) - 1 };
    match kind {
        // A SCALED store converts as the NORM one does: USCALED as UNORM, SSCALED as SNORM.
        // Measured bit for bit on RDNA2 (GFX1036, 16_USCALED and 16_SSCALED against 16_UNORM and
        // 16_SNORM) and on an RX 9070 XT's typed store, every SCALED format it has.
        0 | 2 => {
            let x = if f.is_nan() { 0.0 } else { f.clamp(0.0, 1.0) };
            ((f64::from(x) * f64::from(mask)).round() as u32 & mask, APPROX)
        }
        1 | 3 => {
            let max = (1u32 << (width - 1)) - 1;
            let x = if f.is_nan() { 0.0 } else { f.clamp(-1.0, 1.0) };
            ((f64::from(x) * f64::from(max)).round() as i32 as u32 & mask, APPROX)
        }
        4 => (value.min(mask), 0),
        5 => {
            if width >= 32 {
                (value, 0)
            } else {
                let lim = (1i32 << (width - 1)) - 1;
                ((value as i32).clamp(-lim - 1, lim) as u32 & mask, 0)
            }
        }
        _ => match width {
            32 => (value, 0),
            16 => (u32::from(typed_store_half(value)), 0),
            // A finite value as an RX 9070 XT's typed store has it; RDNA2 (GFX1036) stores a
            // finite negative as 0 and 1.0 as the half's bits, alike. NaN and the infinities are
            // not measured on RDNA2: OPAQUE.
            11 | 10 => (typed_store_small(value, width - 5), if f.is_finite() { 0 } else { OPAQUE }),
            _ => (0, OPAQUE),
        },
    }
}

/// A packed 11- or 10-bit FLOAT channel (`mantissa` 6 or 5 bits): the half's exponent and the
/// high mantissa bits, toward zero; a NaN keeps its high payload bits, at least 1; with no sign
/// bit, a negative value (-0 and -Inf included) is 0.
fn typed_store_small(bits: u32, mantissa: u32) -> u32 {
    if num::nan32(bits) {
        0x1f << mantissa | ((bits & 0x7f_ffff) >> (23 - mantissa)).max(1)
    } else if bits >> 31 != 0 {
        0
    } else {
        u32::from(f32_to_f16(f32::from_bits(bits), true)) >> (10 - mantissa)
    }
}

fn typed_store_half(bits: u32) -> u16 {
    // RDNA2's typed store narrows toward zero regardless of the VALU's FP16 MODE.
    // The format conversion keeps the sign and high payload bits, including signaling NaNs.
    if num::nan32(bits) {
        let sign = (bits >> 16) as u16 & 0x8000;
        let payload = ((bits >> 13) as u16 & 0x03ff).max(1);
        sign | 0x7c00 | payload
    } else {
        f32_to_f16(f32::from_bits(bits), true)
    }
}

/// A channel of a `d16` formatted load, narrowed to the half the register gets. Measured on RDNA2
/// (GFX1036) and alike on GFX12: an integer saturates to 16 bits, a float narrows toward zero
/// and keeps the sign and high payload bits of a NaN, signaling ones included, as a typed store does.
/// A SCALED integer rounds to the nearest half, ties to even, and saturates at 65504 (GFX12).
pub fn d16_load_half(bits: u32, kind: u8) -> u16 {
    match kind {
        2 | 3 => match f32_to_f16(f32::from_bits(bits), false) {
            0x7c00 => 0x7bff,
            0xfc00 => 0xfbff,
            half => half,
        },
        4 => bits.min(0xffff) as u16,
        5 => (bits as i32).clamp(-0x8000, 0x7fff) as u16,
        _ => typed_store_half(bits),
    }
}

/// The format of a T# (word 1 bits 20-28), and its texel's bytes. The title's T#s number formats
/// as GFX11 does (mesa's gfx11-rsrc.json): 20 is 32_UINT on R32_UINT views, 22 32_FLOAT, 29
/// 16_16_FLOAT, 30 10_11_11_FLOAT on R11G11B10_FLOAT, 42 8_8_8_8_UNORM, 57 16_16_16_16_FLOAT, 63
/// 32_32_32_32_FLOAT and 67 5_9_9_9_FLOAT on RGB9E5 views, each on a resource of that DXGI
/// format in a capture's targets.txt. `kind` 7 is the shared-exponent 5_9_9_9.
fn image_format(fmt: u32) -> Option<(Format, usize)> {
    let f = match fmt {
        0..=29 => format(fmt)?,
        30 => format(36)?,
        31 => format(43)?,
        32..=35 => format([44, 45, 48, 49][(fmt - 32) as usize])?,
        36..=63 => format(fmt + 14)?,
        67 => Format { widths: [9, 9, 9, 5], kind: 7 },
        _ => return None,
    };
    Some((f, f.widths.iter().sum::<u32>() as usize / 8))
}

/// A texel's channels x to w as an image load gives them before the T#'s swizzle, each with its
/// taint: a channel the format lacks is 0, and 1 for w.
fn decode_texel(f: Format, bits: u128) -> [(u32, u8); 4] {
    if f.kind == 7 {
        let scale = (f64::from((bits >> 27) as u32 & 0x1f) - 24.0).exp2();
        let m = |k: u32| ((f64::from((bits >> (9 * k)) as u32 & 0x1ff) * scale) as f32).to_bits();
        return [(m(0), 0), (m(1), 0), (m(2), 0), (1f32.to_bits(), 0)];
    }
    let one = f.one();
    let mut at = 0;
    std::array::from_fn(|c| {
        let width = f.widths[c];
        if width == 0 {
            return (if c == 3 { one } else { 0 }, 0);
        }
        let raw = (bits >> at) as u32 & if width >= 32 { u32::MAX } else { (1 << width) - 1 };
        at += width;
        decode_channel(raw, width, f.kind)
    })
}

/// The texel an image store of channels x to w writes, and its taint.
fn encode_texel(f: Format, values: [u32; 4]) -> (u128, u8) {
    if f.kind == 7 {
        // D3D's RGB9E5 rule (round to nearest); the card's own rounding is not measured: APPROX.
        let c = values.map(|v| {
            let x = f32::from_bits(v);
            if x.is_nan() { 0.0 } else { f64::from(x).clamp(0.0, 511.0 / 512.0 * 65536.0) }
        });
        let most = c[0].max(c[1]).max(c[2]);
        let mut e = (most.log2().floor().max(-16.0) + 16.0) as i32;
        if (most / f64::from(e - 24).exp2() + 0.5).floor() >= 512.0 {
            e += 1;
        }
        let m = |x: f64| ((x / f64::from(e - 24).exp2() + 0.5).floor() as u128).min(0x1ff);
        return (m(c[0]) | m(c[1]) << 9 | m(c[2]) << 18 | (e as u128) << 27, APPROX);
    }
    let (mut bits, mut t, mut at) = (0u128, 0u8, 0);
    for (c, &width) in f.widths.iter().enumerate().filter(|(_, w)| **w != 0) {
        let (raw, rt) = encode_channel(values[c], width, f.kind);
        bits |= u128::from(raw) << at;
        t |= rt;
        at += width;
    }
    (bits, t)
}

fn swizzle(sel: u32, chans: &[(u32, u8); 4], one: u32) -> (u32, u8) {
    match sel {
        0 => (0, 0),
        1 => (one, 0),
        4..=7 => chans[sel as usize - 4],
        _ => (0, OPAQUE),
    }
}

struct View {
    va: u64,
    stride: u32,
    records: u32,
    w3: u32,
    t: u8,
    pc: bool,
    origins: [u64; 4],
}

impl Machine<'_> {
    fn view(&self, rsrc: u8) -> View {
        let r = self.sgprs4(rsrc);
        View {
            va: r[0].v | (r[1].v & 0xFFFF) << 32,
            stride: r[1].v as u32 >> 16 & 0x3FFF,
            records: r[2].v as u32,
            w3: r[3].v as u32,
            t: address(r[0].t | r[1].t | r[2].t | r[3].t),
            pc: r[1].t & PCREL != 0,
            origins: [r[0].o, r[1].o, r[2].o, r[3].o],
        }
    }

    /// The OOB_SELECT check as measured on RDNA2: an access is in range only whole (a dword the
    /// limit cuts is neither written nor read; a formatted access spans its element), the
    /// structured check (mode 0) takes `voffset + inst_offset` (not `soffset`) against the stride,
    /// and the raw check (mode 3) takes the full byte offset against `num_records`, never the
    /// index.
    fn in_range(&self, view: &View, index: u32, offset: u32, bytes: u32, indexed: bool) -> bool {
        let records = u64::from(view.records);
        let end = u64::from(offset) + u64::from(bytes);
        let idx = if indexed { u64::from(index) < records } else { records != 0 };
        match view.w3 >> 28 & 3 {
            0 => idx && end <= u64::from(view.stride),
            1 => idx,
            2 => records != 0,
            _ => end <= records,
        }
    }

    pub(crate) fn texels(&mut self, inst: &Instruction, name: &str, fields: &Fields) -> Result<(), Trap> {
        let &Fields::Image { data: Operand::Vector { reg: d, .. }, ref addr, rsrc: Operand::Scalar { code, .. }, dmask, dim, a16, d16, .. } = fields else {
            return self.unsupported(inst, "an image access without VGPR data or SGPR resource");
        };
        if dim != 1 || d16 || !matches!(name, "image_load" | "image_store") {
            return self.unsupported(inst, &format!("{name} of dim {dim}{} on a host that holds images", if d16 { " d16" } else { "" }));
        }
        let w = self.sgprs4(code).map(|x| x.v as u32);
        let base = (u64::from(w[0]) | u64::from(w[1] & 0xff) << 32) << 8;
        let (width, height) = ((w[1] >> 30 | (w[2] & 0xfff) << 2) + 1, (w[2] >> 14 & 0xffff) + 1);
        let Some((format, bytes)) = image_format(w[1] >> 20 & 0x1ff) else {
            return self.unsupported(inst, &format!("image format {}", w[1] >> 20 & 0x1ff));
        };
        let dmask = if dmask == 0 { 1 } else { dmask };
        let et = self.exec_t();
        for lane in self.active() {
            let mut ct = 0;
            let coords: Vec<u32> = regs(addr)
                .map(|r| {
                    let c = self.vgpr(r, lane);
                    ct |= c.t;
                    c.v as u32
                })
                .collect();
            let (x, y) = if a16 { (coords[0] & 0xffff, coords[0] >> 16) } else { (coords[0], coords.get(1).copied().unwrap_or(0)) };
            let inside = x < width && y < height;
            let enabled = (0..4).filter(|c| dmask >> c & 1 != 0);
            if name == "image_store" {
                // shortcut: a channel dmask leaves out is stored as 0; no store of ours leaves one out.
                let mut values = [0u32; 4];
                for (k, c) in enabled.enumerate() {
                    values[c] = self.vgpr(d.wrapping_add(k as u8), lane).v as u32;
                }
                if inside {
                    let texel = encode_texel(format, values).0.to_le_bytes();
                    self.host.store_texel(inst.offset, lane, base, x, y, &texel[..bytes]);
                }
                continue;
            }
            let mut raw = [0u8; 16];
            if inside && !self.host.texel(base, x, y, &mut raw[..bytes]) {
                return Err(Trap::Fault { offset: inst.offset, addr: base, len: bytes as u32, write: false, lane: Some(lane as u8), origins: [0; 6] });
            }
            let channels = decode_texel(format, u128::from_le_bytes(raw));
            let t = plain(ct) | et;
            for (k, c) in enabled.enumerate() {
                let (v, vt) = if inside { swizzle(w[3] >> (3 * c) & 7, &channels, format.one()) } else { (0, 0) };
                self.host.loaded(lane, v);
                self.wave.put_v(usize::from(d.wrapping_add(k as u8)), lane, v, vt | t, 0);
            }
        }
        Ok(())
    }

    pub(crate) fn buffer(&mut self, inst: &Instruction, name: &str, fields: &Fields) -> Result<(), Trap> {
        if name.ends_with("_inv") {
            return Ok(());
        }
        let &Fields::Buffer { data, addr, rsrc, soffset, offset, offen, idxen, format: fmt, lds, cache, .. } = fields else {
            return self.unsupported(inst, name);
        };
        let (Operand::Scalar { code: rsrc, .. }, Operand::Vector { reg: areg, .. }) = (rsrc, addr) else {
            return self.unsupported(inst, name);
        };
        if lds {
            return self.unsupported(inst, "a buffer load into LDS");
        }
        let Some(d) = data.and_then(Operand::vgpr) else {
            return self.unsupported(inst, name);
        };
        let view = self.view(rsrc);
        self.pc_address = view.pc;
        let soff = self.scalar(&soffset);
        let formatted = name.contains("_format_") || fmt.is_some();
        let store = name.contains("_store_");
        let is_atomic = name.contains("_atomic_");
        let d16 = name.contains("_d16_");
        // `_d16_hi`: the one half is the register's high half, the low half stays (GFX1036).
        let d16_hi = name.contains("_d16_hi");
        let add_tid = view.w3 >> 23 & 1 == 1;
        for lane in self.active() {
            let none = Val::default();
            let (vindex, voffset) = match (idxen, offen) {
                (true, true) => (self.vgpr(areg, lane), self.vgpr(areg.wrapping_add(1), lane)),
                (true, false) => (self.vgpr(areg, lane), none),
                (false, true) => (none, self.vgpr(areg, lane)),
                (false, false) => (none, none),
            };
            let index = if add_tid { (vindex.v as u32).wrapping_add(lane as u32) } else { vindex.v as u32 };
            let local_off = (voffset.v as u32).wrapping_add(u32::from(offset));
            let byte_off = local_off.wrapping_add(soff.v as u32);
            let at = view.va.wrapping_add(u64::from(index) * u64::from(view.stride)).wrapping_add(u64::from(byte_off));
            let check_off = if view.w3 >> 28 & 3 == 0 { local_off } else { byte_off };
            let t = view.t | plain(vindex.t | voffset.t | soff.t);
            let l = Some(lane as u8);
            let indexed = idxen || add_tid;
            let [o0, o1, o2, o3] = view.origins;
            let origins = [o0, o1, o2, o3, vindex.o, voffset.o];
            self.viewed(inst, lane as u8, origins);

            if formatted {
                let n = components(name);
                let Some(f) = format(fmt.map_or(view.w3 >> 12 & 0x7F, u32::from)) else {
                    if !store {
                        for c in 0..n.div_ceil(if d16 { 2 } else { 1 }) {
                            self.set_v(d.wrapping_add(c as u8), lane, 0, t | OPAQUE, 0);
                        }
                    }
                    continue;
                };
                let bytes = f.widths.iter().sum::<u32>() / 8;
                let ok = self.in_range(&view, index, check_off, bytes, indexed);
                if store {
                    if !ok {
                        continue;
                    }
                    let mut values = [0u32; 4];
                    let mut wt = t;
                    for c in (0..n).filter(|&c| f.widths[c] != 0) {
                        let x = self.vgpr(d.wrapping_add((if d16 { c / 2 } else { c }) as u8), lane);
                        values[c] = if d16 {
                            let h = if c % 2 == 1 || d16_hi { x.v as u32 >> 16 } else { x.v as u32 & 0xFFFF };
                            match f.kind {
                                4 => h,
                                5 => h as u16 as i16 as u32,
                                _ => f16_to_f32(h as u16).to_bits(),
                            }
                        } else {
                            x.v as u32
                        };
                        wt |= plain(x.t);
                    }
                    let (packed, own) = encode_texel(f, values);
                    self.store(inst, at, &packed.to_le_bytes()[..bytes as usize], wt | own, l, origins)?;
                    continue;
                }
                let mut chans = [(0u32, 0u8); 4];
                if ok {
                    let mut raw = [0u8; 16];
                    let mt = self.load(inst, at, &mut raw[..bytes as usize], l, origins)?;
                    chans = decode_texel(f, u128::from_le_bytes(raw));
                    for (chan, &w) in chans.iter_mut().zip(&f.widths) {
                        if w != 0 {
                            chan.1 |= mt;
                        }
                    }
                }
                let out: [(u32, u8); 4] = std::array::from_fn(|c| {
                    let sel = view.w3 >> (3 * c) & 7;
                    if c < n && (ok || sel == 1) { swizzle(sel, &chans, f.one()) } else { (0, 0) }
                });
                if d16_hi {
                    let held = self.vgpr(d, lane);
                    let half = u32::from(d16_load_half(out[0].0, f.kind));
                    self.set_v(d, lane, into_half(held.v as u32, half, true), t | plain(out[0].1 | held.t), 0);
                } else if d16 {
                    for r in 0..n.div_ceil(2) {
                        let lo = d16_load_half(out[2 * r].0, f.kind);
                        // An odd last channel leaves the register's high half as it was.
                        let (hi, ht) = if 2 * r + 1 < n {
                            (u32::from(d16_load_half(out[2 * r + 1].0, f.kind)), out[2 * r + 1].1)
                        } else {
                            let held = self.vgpr(d.wrapping_add(r as u8), lane);
                            (held.v as u32 >> 16, held.t)
                        };
                        let ht = out[2 * r].1 | ht;
                        self.set_v(d.wrapping_add(r as u8), lane, u32::from(lo) | hi << 16, t | plain(ht), 0);
                    }
                } else {
                    for (c, &(value, vt)) in out.iter().enumerate().take(n) {
                        self.set_v(d.wrapping_add(c as u8), lane, value, t | vt, 0);
                    }
                }
                continue;
            }

            if is_atomic {
                let wide = name.ends_with("_x2");
                let bytes = if wide { 8 } else { 4 };
                if !self.in_range(&view, index, check_off, bytes, indexed) {
                    if cache.glc {
                        self.set_v64(d, lane, 0, t, wide);
                    }
                    continue;
                }
                let mut raw = [0u8; 8];
                let mt = self.load(inst, at, &mut raw[..bytes as usize], l, origins)?;
                let old = u64::from_le_bytes(raw);
                let cmp = if name.contains("cmpswap") { self.vgprs(d.wrapping_add(1 + u8::from(wide)), lane, wide).v } else { 0 };
                let xt = (0..4).fold(0, |m, k| m | self.wave.vt[usize::from(d.wrapping_add(k))][lane]);
                let Some(new) = atomic(name, old, self.vgprs(d, lane, wide).v, cmp, wide) else {
                    return self.unsupported(inst, name);
                };
                self.store(inst, at, &new.to_le_bytes()[..bytes as usize], t | mt | xt | OPAQUE, l, origins)?;
                if cache.glc {
                    self.set_v64(d, lane, old, t | mt | OPAQUE, wide);
                }
                continue;
            }

            if let Some((bytes, signed)) = narrow_bytes(name) {
                let ok = self.in_range(&view, index, check_off, bytes as u32, indexed);
                if store {
                    if ok {
                        let x = self.vgpr(d, lane);
                        self.store(inst, at, &(x.v as u32).to_le_bytes()[..bytes], t | x.t, l, origins)?;
                    }
                } else {
                    let mut raw = [0u8; 4];
                    let mt = if ok { self.load(inst, at, &mut raw[..bytes], l, origins)? } else { 0 };
                    self.set_v(d, lane, extend(u32::from_le_bytes(raw), bytes, signed), t | mt, 0);
                }
                continue;
            }

            for k in 0..data_dwords(name) {
                // Each mode keeps the dword's width in one widened addition, as the SPIR-V `within`
                // does, so a dword whose offset wraps past 2^32 is out of range in both offline
                // paths: mode 0 against the stride, mode 3 against num_records (1 and 2 check no
                // offset). How the card bounds such a dword is not measured.
                let ok = self.in_range(&view, index, check_off, 4 * (u32::from(k) + 1), indexed);
                let a = at.wrapping_add(4 * u64::from(k));
                let r = d.wrapping_add(k);
                if store {
                    if ok {
                        let x = self.vgpr(r, lane);
                        self.store(inst, a, &(x.v as u32).to_le_bytes(), t | x.t, l, origins)?;
                    }
                } else if ok {
                    let v = self.load_u32(inst, a, l, origins)?;
                    self.set_v(r, lane, v.v as u32, t | v.t, v.o);
                } else {
                    self.set_v(r, lane, 0, t, 0);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn flat(&mut self, inst: &Instruction, name: &str, fields: &Fields) -> Result<(), Trap> {
        let &Fields::Flat { dst, addr, data, saddr, offset, lds, .. } = fields else {
            return self.unsupported(inst, name);
        };
        if lds || inst.encoding == crate::gfx10::Encoding::Scratch {
            return self.unsupported(inst, name);
        }
        let base = match saddr {
            Some(Operand::Scalar { code, .. }) if code != NULL => {
                let lo = self.get_s(code);
                let hi = self.get_s(code.saturating_add(1));
                Some((lo.v | hi.v << 32, address(lo.t | hi.t), [lo.o, hi.o], hi.t & PCREL != 0))
            }
            _ => None,
        };
        let load = name.contains("_load_");
        let is_atomic = name.contains("_atomic_");
        for lane in self.active() {
            let (mut at, mut t, mut origins) = match base {
                Some((va, t, o, _)) => (va, t, [o[0], o[1], 0, 0, 0, 0]),
                None => (0, 0, [0; 6]),
            };
            self.pc_address = base.is_some_and(|b| b.3);
            if let Some(Operand::Vector { reg: a, dwords }) = addr {
                let lo = self.vgpr(a, lane);
                t |= address(lo.t);
                if dwords >= 2 {
                    let hi = self.vgpr(a.wrapping_add(1), lane);
                    at = at.wrapping_add(lo.v | hi.v << 32);
                    t |= address(hi.t);
                    self.pc_address |= hi.t & PCREL != 0;
                    if base.is_none() {
                        origins = [lo.o, hi.o, 0, 0, 0, 0];
                    }
                } else {
                    at = at.wrapping_add(lo.v);
                    origins[2] = lo.o;
                }
            }
            at = at.wrapping_add(i64::from(offset) as u64);
            let l = Some(lane as u8);
            if is_atomic {
                let wide = name.ends_with("_x2");
                let bytes = if wide { 8 } else { 4 };
                let Some(x) = data.and_then(Operand::vgpr) else {
                    return self.unsupported(inst, name);
                };
                let mut raw = [0u8; 8];
                let mt = self.load(inst, at, &mut raw[..bytes], l, origins)?;
                let old = u64::from_le_bytes(raw);
                let cmp = if name.contains("cmpswap") { self.vgprs(x.wrapping_add(1 + u8::from(wide)), lane, wide).v } else { 0 };
                let Some(new) = atomic(name, old, self.vgprs(x, lane, wide).v, cmp, wide) else {
                    return self.unsupported(inst, name);
                };
                self.store(inst, at, &new.to_le_bytes()[..bytes], t | mt | OPAQUE, l, origins)?;
                if let Some(d) = dst.and_then(Operand::vgpr) {
                    self.set_v64(d, lane, old, t | mt | OPAQUE, wide);
                }
                continue;
            }
            if load {
                let Some(d) = dst.and_then(Operand::vgpr) else {
                    return self.unsupported(inst, name);
                };
                if let Some((bytes, signed)) = narrow_bytes(name) {
                    let mut raw = [0u8; 4];
                    let mt = self.load(inst, at, &mut raw[..bytes], l, origins)?;
                    let value = extend(u32::from_le_bytes(raw), bytes, signed);
                    if name.contains("_d16") {
                        let old = self.vgpr(d, lane);
                        self.set_v(d, lane, into_half(old.v as u32, value, name.ends_with("_hi")), t | mt | plain(old.t), 0);
                    } else {
                        self.set_v(d, lane, value, t | mt, 0);
                    }
                    continue;
                }
                for k in 0..data_dwords(name) {
                    let v = self.load_u32(inst, at.wrapping_add(4 * u64::from(k)), l, origins)?;
                    self.set_v(d.wrapping_add(k), lane, v.v as u32, t | v.t, v.o);
                }
                continue;
            }
            let Some(x) = data.and_then(Operand::vgpr) else {
                return self.unsupported(inst, name);
            };
            if let Some((bytes, _)) = narrow_bytes(name) {
                let v = self.vgpr(x, lane);
                let value = if name.ends_with("_hi") { v.v as u32 >> 16 } else { v.v as u32 };
                self.store(inst, at, &value.to_le_bytes()[..bytes], t | v.t, l, origins)?;
                continue;
            }
            for k in 0..data_dwords(name) {
                let v = self.vgpr(x.wrapping_add(k), lane);
                self.store(inst, at.wrapping_add(4 * u64::from(k)), &(v.v as u32).to_le_bytes(), t | v.t, l, origins)?;
            }
        }
        Ok(())
    }

    fn lds_load(&mut self, at: u32, bytes: usize) -> (u64, u8) {
        let mut raw = [0u8; 8];
        let mut t = 0;
        for (k, r) in raw.iter_mut().enumerate().take(bytes) {
            let a = at as usize + k;
            match self.wave.lds.get(a) {
                Some(&b) => {
                    *r = b;
                    t |= self.wave.lds_t[a];
                }
                None => t |= OPAQUE,
            }
        }
        (u64::from_le_bytes(raw), t)
    }

    fn lds_store(&mut self, at: u32, value: u64, bytes: usize, t: u8) {
        let t = plain(t) | self.wave.ctl;
        let step = self.fx.steps;
        for k in 0..bytes {
            let a = at as usize + k;
            if a < self.wave.lds.len() {
                let byte = (value >> (8 * k)) as u8;
                let clash = self.wave.lds_step[a] == step && self.wave.lds[a] != byte;
                self.wave.lds[a] = byte;
                self.wave.lds_t[a] = t | if clash { OPAQUE } else { 0 };
                self.wave.lds_step[a] = step;
            }
        }
    }

    pub(crate) fn ds(&mut self, inst: &Instruction, name: &str, fields: &Fields) -> Result<(), Trap> {
        let &Fields::Ds { dst, addr, ref data, offset0, offset1, gds } = fields else {
            return self.unsupported(inst, name);
        };
        if name == "ds_nop" {
            return Ok(());
        }
        if gds || name.starts_with("ds_gws") || name == "ds_ordered_count" {
            return self.unsupported(inst, "a GDS instruction");
        }
        let lanes = self.lanes();
        let exec = self.exec();
        let et = self.exec_t();
        let [d, a, x0, x1] = [dst, addr, data.first().copied(), data.get(1).copied()].map(|o| o.and_then(Operand::vgpr));
        let off16 = u32::from(offset0) | u32::from(offset1) << 8;

        match name {
            "ds_bpermute_b32" | "ds_permute_b32" => {
                let (Some(d), Some(a), Some(x)) = (d, a, x0) else {
                    return self.unsupported(inst, name);
                };
                let mut out = vec![Val::default(); lanes];
                let forward = name == "ds_permute_b32";
                for lane in self.active() {
                    let index = self.vgpr(a, lane);
                    let idx = (index.v as u32).wrapping_add(off16) >> 2;
                    let it = plain(index.t);
                    let other = lane & !31 | (idx as usize & 31);
                    self.fx.cross_lane.0 += 1;
                    self.fx.cross_lane.1 += u64::from(!forward && !(other < lanes && exec >> other & 1 == 1));
                    if forward {
                        if other < lanes {
                            let s = self.vgpr(x, lane);
                            out[other] = Val { t: s.t | it, o: 0, ..s };
                        }
                    } else if other < lanes && exec >> other & 1 == 1 {
                        let s = self.vgpr(x, other);
                        out[lane] = Val { t: s.t | it, ..s };
                    } else {
                        out[lane] = Val { v: 0, t: it, o: 0 };
                    }
                }
                for lane in self.active() {
                    self.set_v(d, lane, out[lane].v as u32, out[lane].t, out[lane].o);
                }
                return Ok(());
            }
            "ds_swizzle_b32" => {
                let (Some(d), Some(a)) = (d, a) else {
                    return self.unsupported(inst, name);
                };
                let pattern = off16;
                let mut out = vec![Val::default(); lanes];
                for lane in self.active() {
                    let other = if pattern & 0x8000 != 0 {
                        lane & !3 | (pattern >> (2 * (lane & 3)) & 3) as usize
                    } else {
                        let k = lane & 31;
                        let k = (k & (pattern & 0x1F) as usize | (pattern >> 5 & 0x1F) as usize) ^ (pattern >> 10 & 0x1F) as usize;
                        lane & !31 | k
                    };
                    self.fx.cross_lane.0 += 1;
                    self.fx.cross_lane.1 += u64::from(!(other < lanes && exec >> other & 1 == 1));
                    out[lane] = if other < lanes && exec >> other & 1 == 1 {
                        Val { o: 0, ..self.vgpr(a, other) }
                    } else {
                        Val::default()
                    };
                }
                for lane in self.active() {
                    self.set_v(d, lane, out[lane].v as u32, out[lane].t, 0);
                }
                return Ok(());
            }
            "ds_append" | "ds_consume" => {
                let Some(d) = d else {
                    return self.unsupported(inst, name);
                };
                let count = exec.count_ones();
                let (old, t) = self.lds_load(off16, 4);
                let old = old as u32;
                let new = if name == "ds_append" { old.wrapping_add(count) } else { old.wrapping_sub(count) };
                self.lds_store(off16, u64::from(new), 4, t | et);
                self.fx.ambiguous += 1;
                for lane in self.active() {
                    self.set_v(d, lane, old, t | OPAQUE, 0);
                }
                return Ok(());
            }
            _ => {}
        }

        let Some(a) = a else {
            return self.unsupported(inst, name);
        };
        let pair = ds_pair(name);
        let st64 = name.contains("st64");
        let wide = name.ends_with("_b64") || name.ends_with("_u64") || name.ends_with("_i64") || name.ends_with("_f64");
        let elem = if wide { 8usize } else { 4 };
        for lane in self.active() {
            let base = self.vgpr(a, lane);
            let (base, at) = (base.v as u32, plain(base.t));
            if pair {
                let scale = elem as u32 * if st64 { 64 } else { 1 };
                let p0 = base.wrapping_add(u32::from(offset0) * scale);
                let p1 = base.wrapping_add(u32::from(offset1) * scale);
                if name.starts_with("ds_read") {
                    let Some(d) = d else {
                        return self.unsupported(inst, name);
                    };
                    let (v0, t0) = self.lds_load(p0, elem);
                    let (v1, t1) = self.lds_load(p1, elem);
                    self.set_v64(d, lane, v0, t0 | at, wide);
                    self.set_v64(d.wrapping_add(1 + u8::from(wide)), lane, v1, t1 | at, wide);
                } else if name.starts_with("ds_write") {
                    let (Some(x0), Some(x1)) = (x0, x1) else {
                        return self.unsupported(inst, name);
                    };
                    for (p, x) in [(p0, x0), (p1, x1)] {
                        let x = self.vgprs(x, lane, wide);
                        self.lds_store(p, x.v, elem, x.t | at | et);
                    }
                } else {
                    return self.unsupported(inst, name);
                }
                continue;
            }
            let p = base.wrapping_add(off16);
            if name.starts_with("ds_read") {
                let Some(d) = d else {
                    return self.unsupported(inst, name);
                };
                let (bytes, signed) = narrow_bytes(name).unwrap_or((4 * usize::from(data_dwords(name)), false));
                if bytes > 8 {
                    for k in 0..bytes / 4 {
                        let (v, t) = self.lds_load(p.wrapping_add(4 * k as u32), 4);
                        self.set_v(d.wrapping_add(k as u8), lane, v as u32, t | at, 0);
                    }
                    continue;
                }
                let (v, t) = self.lds_load(p, bytes);
                let value = extend(v as u32, bytes, signed);
                if name.contains("_d16") {
                    let old = self.vgpr(d, lane);
                    self.set_v(d, lane, into_half(old.v as u32, value, name.ends_with("_hi")), t | at | plain(old.t), 0);
                } else {
                    self.set_v(d, lane, value, t | at, 0);
                    if bytes == 8 {
                        self.set_v(d.wrapping_add(1), lane, (v >> 32) as u32, t | at, 0);
                    }
                }
                continue;
            }
            if name.starts_with("ds_write") {
                let Some(x) = x0 else {
                    return self.unsupported(inst, name);
                };
                let bytes = narrow_bytes(name).map_or(4 * usize::from(data_dwords(name)), |n| n.0);
                if bytes <= 2 {
                    let v = self.vgpr(x, lane);
                    let value = if name.ends_with("_hi") { v.v >> 16 } else { v.v };
                    self.lds_store(p, value, bytes, v.t | at | et);
                } else {
                    for k in 0..bytes / 4 {
                        let v = self.vgpr(x.wrapping_add(k as u8), lane);
                        self.lds_store(p.wrapping_add(4 * k as u32), v.v, 4, v.t | at | et);
                    }
                }
                continue;
            }
            let Some(x) = x0 else {
                return self.unsupported(inst, name);
            };
            let returns = name.contains("_rtn");
            let stem = name.strip_prefix("ds_").unwrap_or(name);
            let stem = stem.rsplit_once('_').map_or(stem, |(s, _)| s);
            let stem = stem.trim_end_matches("_rtn");
            let (old, ot) = self.lds_load(p, elem);
            let value = self.vgprs(x, lane, wide);
            let second = x1.map(|r| self.vgpr(r, lane));
            let op = match (stem, name.rsplit('_').next().and_then(|ty| ty.bytes().next())) {
                ("wrxchg", _) => "swap",
                ("cmpst", _) => "cmpswap",
                ("min", Some(b'f')) => "fmin",
                ("max", Some(b'f')) => "fmax",
                ("min_i", _) | ("min", Some(b'i')) => "smin",
                ("max_i", _) | ("max", Some(b'i')) => "smax",
                ("min_u" | "min", _) => "umin",
                ("max_u" | "max", _) => "umax",
                (other, _) => other,
            };
            let (operand, cmp) = if stem == "cmpst" { (second.map_or(0, |s| s.v), value.v) } else { (value.v, 0) };
            let Some(new) = atomic(op, old, operand, cmp, wide) else {
                return self.unsupported(inst, name);
            };
            let t = ot | value.t | at | second.map_or(0, |s| s.t) | OPAQUE;
            self.lds_store(p, new, elem, t | et);
            if returns && let Some(d) = d {
                self.set_v64(d, lane, old, ot | at | OPAQUE, wide);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_texels_decode_and_encode_by_the_tsharp_format() {
        let one = 1f32.to_bits();
        let f = |x: f32| x.to_bits();
        for (fmt, bits, channels) in [
            (20, 0x8123_4567u128, [0x8123_4567, 0, 0, 1]),
            (22, u128::from(f(-2.5)), [f(-2.5), 0, 0, one]),
            (29, 0xbc00_3800, [f(0.5), f(-1.0), 0, one]),
            (30, 0x3c0 | 0x380 << 11 | 0x200 << 22, [one, f(0.5), f(2.0), one]),
            (42, 0x40ff_8000, [0, f(128.0 / 255.0), one, f(64.0 / 255.0)]),
            (57, 0x4000_3c00_b800_0000, [0, f(-0.5), one, f(2.0)]),
            (63, u128::from(f(4.0)) << 96 | u128::from(f(3.0)) << 64 | u128::from(f(2.0)) << 32 | u128::from(one), [one, f(2.0), f(3.0), f(4.0)]),
            (67, 0x601b_ea07, [f(7.0 / 4096.0), f(501.0 / 4096.0), f(6.0 / 4096.0), one]),
        ] {
            let (format, bytes) = image_format(fmt).unwrap();
            assert_eq!(bytes * 8, format.widths.iter().sum::<u32>() as usize, "format {fmt}");
            assert_eq!(decode_texel(format, bits).map(|c| c.0), channels, "format {fmt} decodes");
            assert_eq!(encode_texel(format, channels).0, bits, "format {fmt} encodes");
        }
        let (rgb9e5, _) = image_format(67).unwrap();
        assert_eq!(encode_texel(rgb9e5, [f(-1.0), f(f32::NAN), 0, 0]).0, 0, "RGB9E5 stores nothing below 0");
        assert!(image_format(132).is_none());
    }

    #[test]
    fn image_loads_and_stores_go_through_a_host_that_holds_images() {
        use super::super::{EXEC, Host, Machine, Program, Wave};

        struct Images {
            rgb9e5: [u32; 8],
            stored: Vec<(usize, usize, u64, u32, u32, Vec<u8>)>,
            loaded: Vec<(usize, u32)>,
        }
        impl Host for Images {
            fn read(&mut self, _addr: u64, _out: &mut [u8]) -> bool {
                false
            }
            fn holds_images(&self) -> bool {
                true
            }
            fn texel(&mut self, base: u64, x: u32, y: u32, out: &mut [u8]) -> bool {
                if base != 0x12_3456_7800 {
                    return false;
                }
                out.copy_from_slice(&self.rgb9e5[(y * 4 + x) as usize].to_le_bytes());
                true
            }
            fn store_texel(&mut self, offset: usize, lane: usize, base: u64, x: u32, y: u32, bytes: &[u8]) {
                self.stored.push((offset, lane, base, x, y, bytes.to_vec()));
            }
            fn loaded(&mut self, lane: usize, dword: u32) {
                self.loaded.push((lane, dword));
            }
        }
        let tsharp = |base: u64, fmt: u32| [(base >> 8) as u32, (base >> 40) as u32 & 0xff | fmt << 20 | 3 << 30, 1 << 14, 4 | 5 << 3 | 6 << 6 | 1 << 9];
        let mimg = |op: u32, dmask: u32, vdata: u32, vaddr: u32, srsrc: u32, a16: bool| {
            [0xF000_0000 | op << 18 | dmask << 8 | 1 << 3, vaddr | vdata << 8 | (srsrc / 4) << 16 | u32::from(a16) << 30]
        };
        let code: Vec<u8> = [
            mimg(0, 0xf, 4, 0, 8, false),  // image_load v[4:7], v[0:1], s[8:15] dmask:0xf
            mimg(0, 0x6, 10, 2, 8, true),  // image_load v[10:11], v2, s[8:15] dmask:0x6 a16
            mimg(8, 0x1, 12, 0, 16, false), // image_store v12, v[0:1], s[16:23]
        ]
        .into_iter()
        .flatten()
        .chain([0xBF81_0000])
        .flat_map(u32::to_le_bytes)
        .collect();
        let program = Program::new(&code, false).unwrap();
        assert_eq!(program.insts.iter().map(|i| i.name().unwrap()).collect::<Vec<_>>(), ["image_load", "image_load", "image_store", "s_endpgm"]);
        let mut wave = Wave::new(0);
        wave.s[usize::from(EXEC)] = 0b11;
        wave.s[8..12].copy_from_slice(&tsharp(0x12_3456_7800, 67));
        wave.s[16..20].copy_from_slice(&tsharp(0xab_cdef_0000, 20));
        (wave.v[0][0], wave.v[1][0], wave.v[2][0], wave.v[12][0]) = (3, 1, 3 | 1 << 16, 0x601b_ea07);
        (wave.v[0][1], wave.v[1][1], wave.v[2][1], wave.v[12][1]) = (4, 0, 4, 7);
        for r in [4, 5, 6, 7, 10, 11] {
            wave.v[r][1] = 0xdead_beef;
        }
        let mut host = Images { rgb9e5: [0; 8], stored: Vec::new(), loaded: Vec::new() };
        host.rgb9e5[7] = 0x601b_ea07;
        let mut m = Machine::new(&program, wave, &mut host);
        m.run().unwrap();
        let lane = |r: usize, l: usize| m.wave.v[r][l];
        let f = |x: f32| x.to_bits();
        assert_eq!([4, 5, 6, 7].map(|r| lane(r, 0)), [f(7.0 / 4096.0), f(501.0 / 4096.0), f(6.0 / 4096.0), f(1.0)]);
        assert_eq!([10, 11].map(|r| lane(r, 0)), [f(501.0 / 4096.0), f(6.0 / 4096.0)], "dmask 0x6 packs y and z");
        assert_eq!([4, 5, 6, 7, 10, 11].map(|r| lane(r, 1)), [0; 6], "outside the image reads 0");
        assert_eq!(m.fx.side, [0; 64], "a store through the host is not hashed");
        drop(m);
        assert_eq!(host.stored, [(0x10, 0, 0xab_cdef_0000, 3, 1, 0x601b_ea07u32.to_le_bytes().to_vec())]);
        assert_eq!(host.loaded.len(), 12, "each lane's six loaded dwords are kept, in order");
        assert_eq!(host.loaded[..5], [(0, f(7.0 / 4096.0)), (0, f(501.0 / 4096.0)), (0, f(6.0 / 4096.0)), (0, f(1.0)), (1, 0)]);

        struct Fed(Vec<u32>);
        impl Host for Fed {
            fn read(&mut self, _addr: u64, _out: &mut [u8]) -> bool {
                false
            }
            fn recorded(&mut self, _lane: usize) -> Option<u32> {
                (!self.0.is_empty()).then(|| self.0.remove(0))
            }
        }
        let mut wave = Wave::new(0);
        wave.s[usize::from(EXEC)] = 0b1;
        let mut fed = Fed(vec![11, 22, 33, 44]);
        let mut m = Machine::new(&program, wave, &mut fed);
        m.run().unwrap();
        assert_eq!([4, 5, 6, 7].map(|r| m.wave.v[r][0]), [11, 22, 33, 44]);
        drop(m);
        assert!(fed.0.is_empty(), "the second load finds nothing left and hashes");
    }

    #[test]
    fn d16_loads_saturate_integers_and_narrow_floats_toward_zero() {
        // buffer_load_format_d16_x on GFX1036: element, width, kind, the low half loaded.
        for (element, width, kind, loaded) in [
            (0x7c00_fc00, 32, 6, 0x7bff),
            (0x477f_ff00, 32, 6, 0x7bff),
            (0xfdfb, 16, 6, 0xfdfb),
            (0xfdff, 16, 6, 0xfdff),
            (0xffff, 16, 2, 0x7bff),
            (0x0001_0000, 32, 4, 0xffff),
            (0x0000_8000, 32, 5, 0x7fff),
            // GFX1201: a SCALED integer rounds to nearest.
            (0x7fff, 16, 2, 0x7800),
            (0x477f, 16, 2, 0x7478),
        ] {
            let (value, _) = decode_channel(element, width, kind);
            assert_eq!(d16_load_half(value, kind), loaded, "element {element:08x}");
        }
    }

    #[test]
    fn typed_float16_stores_truncate_and_keep_nan_payload_bits() {
        // Raw destination half words read from R16_FLOAT and RGBA16_FLOAT on GFX1036.
        for (input, expected) in [
            (0x3f80_3000, 0x3c01), (0xbeff_ffff, 0xb7ff),
            (0x477f_f000, 0x7bff), (0x7f80_0000, 0x7c00),
            (0x7f81_8000, 0x7c0c), (0xffc1_8100, 0xfe0c),
            (0x7f80_0001, 0x7c01), (0xff80_0001, 0xfc01),
            (0x3380_0000, 0x0001), (0x8000_0000, 0x8000),
        ] {
            assert_eq!(encode_channel(input, 16, 6), (expected, 0), "input {input:08x}");
        }
        for raw in 0..=u16::MAX {
            assert_eq!(typed_store_half(f16_to_f32(raw).to_bits()), raw);
        }
    }

    #[test]
    fn packed_small_float_stores_drop_negatives_and_truncate() {
        // Channels of words an RX 9070 XT's typed store wrote into 10_11_11_FLOAT and
        // 11_11_10_FLOAT (jaxe-gpu's typed_buffer_accesses_on_the_card_match_the_translation).
        for (input, width, expected) in [
            (0x3f80_0000, 11, 0x3c0), (0xbf80_0000, 11, 0), (0x3f00_0000, 10, 0x1c0),
            (0xc700_0100, 11, 0), (0x447f_e000, 11, 0x63f), (0x4480_0000, 10, 0x320),
            (0x3b81_0205, 11, 0x1c0), (0xbb81_0205, 11, 0), (0x3c41_8305, 10, 0x110),
            (0x3f80_0000, 10, 0x1e0), (0x3f00_0000, 11, 0x380), (0x4480_0000, 11, 0x640),
            (0x3b81_0205, 10, 0x0e0), (0x3c41_8305, 11, 0x220),
        ] {
            assert_eq!(encode_channel(input, width, 6), (expected, 0), "input {input:08x}, {width} bits");
        }
        // X of 10_11_11_FLOAT (36, 11 bits) and 11_11_10_FLOAT (43, 10 bits) on GFX1036:
        // 1.0 stored 3c0 and 1e0, and -1, -1.5, -2.5 and -32769 stored 0 in both.
        for width in [11, 10] {
            for input in [-1.0f32, -1.5, -2.5, -32769.0] {
                assert_eq!(encode_channel(input.to_bits(), width, 6), (0, 0), "input {input}, {width} bits");
            }
        }
        assert_eq!(encode_channel(1.0f32.to_bits(), 11, 6), (0x3c0, 0));
        assert_eq!(encode_channel(1.0f32.to_bits(), 10, 6), (0x1e0, 0));
        assert_eq!(encode_channel(0x8000_0000, 11, 6), (0, 0));
        // Not measured on RDNA2, so OPAQUE: -Inf as other negatives, Inf and NaN as the half rule has them.
        for (input, width, expected) in [
            (0xff80_0000, 10, 0), (0x7f80_0000, 11, 0x7c0), (0x7f80_0000, 10, 0x3e0),
            (0x7fc0_0000, 11, 0x7e0), (0x7f80_0001, 11, 0x7c1), (0xffc0_0000, 10, 0x3f0),
        ] {
            assert_eq!(encode_channel(input, width, 6), (expected, OPAQUE), "input {input:08x}, {width} bits");
        }
        assert_eq!(encode_channel(0x7f7f_ffff, 11, 6), (0x7bf, 0));
    }

    #[test]
    fn scaled_stores_convert_as_normalized_ones() {
        // buffer_store_format_x on GFX1036: 16_USCALED stored what 16_UNORM did and
        // 16_SSCALED what 16_SNORM did, bit for bit; the words, by input.
        for (input, unorm, snorm) in [
            (-1.0f32, 0x0000, 0x8001),
            (-0.5, 0x0000, 0xc000),
            (0.25, 0x4000, 0x2000),
            (0.5, 0x8000, 0x4000),
            (2.0, 0xffff, 0x7fff),
        ] {
            assert_eq!(encode_channel(input.to_bits(), 16, 2), (unorm, APPROX), "16_USCALED {input}");
            assert_eq!(encode_channel(input.to_bits(), 16, 3), (snorm, APPROX), "16_SSCALED {input}");
        }
        // The rest of that measurement's inputs and more, at every SCALED width, against NORM.
        for input in [-1.0f32, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75, 1.0, 2.0, 1000.0, -1000.0, f32::NAN] {
            for width in [2, 8, 10, 11, 16] {
                assert_eq!(encode_channel(input.to_bits(), width, 2), encode_channel(input.to_bits(), width, 0), "USCALED {input}, {width} bits");
                assert_eq!(encode_channel(input.to_bits(), width, 3), encode_channel(input.to_bits(), width, 1), "SSCALED {input}, {width} bits");
            }
        }
    }

    #[test]
    fn normalized_store_rounds_the_exact_product_away_on_ties() {
        // Native 0.3f32 * 65535 rounds up. Rounding the product to f32 first
        // makes it exactly 19660.5 and a second nearest-even round rounds down.
        for (value, width, kind, native) in [
            (0.3f32.to_bits(), 16, 0, 19661),
            (0.3f32.to_bits(), 8, 0, 77),
            (0.5f32.to_bits(), 8, 0, 128),
            (0.5f32.to_bits(), 16, 1, 16384),
            ((-0.5f32).to_bits(), 16, 1, 0xc000),
            ((-0.5f32).to_bits(), 2, 1, 3),
            (0x7f80_0001, 16, 1, 0),
            (0xffc0_0000, 8, 0, 0),
            (f32::INFINITY.to_bits(), 16, 0, 65535),
            (f32::NEG_INFINITY.to_bits(), 16, 1, 0x8001),
        ] {
            assert_eq!(encode_channel(value, width, kind).0, native, "input {value:08x}, {width} bits, kind {kind}");
        }
    }

    /// A stride of 0 with an index, by OOB_SELECT, and ADD_TID_ENABLE with and without one: the
    /// rules the card's own instructions follow on GFX12 (`native_buffer_bounds_and_addressing_
    /// follow_the_interpreter`. With a stride of 0 the index adds nothing to the address,
    /// and only OOB_SELECT 0 and 1 check it; ADD_TID adds the lane to the index, which is then
    /// checked as an index even without IDXEN.
    #[test]
    fn a_zero_stride_index_and_add_tid_follow_oob_select() {
        use super::super::{EXEC, Host, Machine, Program, Wave};

        struct Words(u64);
        impl Host for Words {
            fn read(&mut self, addr: u64, out: &mut [u8]) -> bool {
                let at = addr - self.0;
                for (k, byte) in out.iter_mut().enumerate() {
                    *byte = (0x5eed_0000 | ((at as u32 + k as u32) & !3)).to_le_bytes()[(at as usize + k) % 4];
                }
                true
            }
        }
        const BASE: u64 = 0x1000_0000;
        type Case = (u32, u32, u32, bool, bool, [Option<u32>; 4]);
        let cases: [Case; 9] = [
            (0, 0, 8, false, true, [None; 4]),
            (1, 0, 3, false, true, [Some(0), Some(0), None, None]),
            (2, 0, 1, false, true, [Some(0); 4]),
            (2, 0, 0, false, true, [None; 4]),
            (3, 0, 4, false, true, [Some(0); 4]),
            (3, 0, 3, false, true, [None; 4]),
            (1, 16, 3, true, false, [Some(0), Some(16), Some(32), None]),
            (0, 16, 4, true, true, [Some(16), Some(48), None, None]),
            (3, 16, 4, true, true, [Some(16), Some(48), Some(80), Some(112)]),
        ];
        for (k, &(oob, stride, records, add_tid, idxen, expected)) in cases.iter().enumerate() {
            // buffer_load_dword v4, v2, s[4:7], 0 [idxen]
            let w0 = 0xE030_0000 | u32::from(idxen) << 13;
            let code: Vec<u8> = [w0, 0x8001_0402, 0xBF81_0000].into_iter().flat_map(u32::to_le_bytes).collect();
            let program = Program::new(&code, true).unwrap();
            let mut wave = Wave::new(0);
            wave.s[usize::from(EXEC)] = 0xF;
            wave.s[4] = BASE as u32;
            wave.s[5] = stride << 16;
            wave.s[6] = records;
            wave.s[7] = u32::from(add_tid) << 23 | oob << 28;
            for lane in 0..4 {
                wave.v[2][lane] = lane as u32 + 1;
                wave.v[4][lane] = 0xdead_beef;
            }
            let mut host = Words(BASE);
            let mut m = Machine::new(&program, wave, &mut host);
            m.run().unwrap();
            let got: [u32; 4] = std::array::from_fn(|lane| m.wave.v[4][lane]);
            let want = expected.map(|at| at.map_or(0, |at| 0x5eed_0000 | at));
            assert_eq!(got, want, "case {k}");
        }
    }

    /// OOB_SELECT 3 takes dword k of a buffer access at byte offset `off` as in range when
    /// `off + 4 * (k + 1) <= num_records` in one widened addition, as the SPIR-V `within` does
    /// (spirv/mem.rs) and mode 0 here does: an offset near 2^32 does not wrap a later dword's
    /// check back into range, and no dword is read or written past `va + num_records`.
    #[test]
    fn oob_select_3_checks_each_dword_of_a_wide_access_unwrapped() {
        use super::super::{EXEC, Host, Machine, Program, Wave};

        const BASE: u64 = 0x1000_0000;
        /// The dword at `at`: its offset from `BASE`, the low 12 bits and bits 32-35, so a dword
        /// 4 GiB on reads a value of its own.
        fn word(at: u64) -> u32 {
            let rel = at.wrapping_sub(BASE);
            0x5eed_0000 | rel as u32 & 0xFFF | ((rel >> 32) as u32 & 0xF) << 12
        }
        struct Everywhere;
        impl Host for Everywhere {
            fn read(&mut self, addr: u64, out: &mut [u8]) -> bool {
                for (k, byte) in out.iter_mut().enumerate() {
                    let at = addr.wrapping_add(k as u64);
                    *byte = word(at & !3).to_le_bytes()[(at % 4) as usize];
                }
                true
            }
        }
        // buffer_{load,store}_dwordxN v[4:], off, s[4:7], s10: num_records 8, the offset in s10.
        let forms = [
            (0xE034_0000u32, "buffer_load_dwordx2", 2usize),
            (0xE038_0000, "buffer_load_dwordx4", 4),
            (0xE074_0000, "buffer_store_dwordx2", 2),
            (0xE078_0000, "buffer_store_dwordx4", 4),
        ];
        for (w0, name, n) in forms {
            for off in [0xFFFF_FFFCu32, 4, 8, 0] {
                let words = [w0, 10 << 24 | 1 << 16 | 4 << 8, 0xBF81_0000];
                let code: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
                let program = Program::new(&code, false).unwrap();
                assert_eq!(program.insts[0].name(), Some(name));
                let mut wave = Wave::new(0);
                wave.s[usize::from(EXEC)] = 1;
                wave.s[4] = BASE as u32;
                wave.s[5] = (BASE >> 32) as u32;
                wave.s[6] = 8;
                wave.s[7] = 3 << 28;
                wave.s[10] = off;
                for k in 0..4 {
                    wave.v[4 + k][0] = 0xdead_beef;
                }
                let mut host = Everywhere;
                let mut m = Machine::new(&program, wave, &mut host);
                m.run().unwrap();
                // The dwords in range: `off + 4 * (k + 1) <= 8` in 64 bits.
                let fits: Vec<usize> = (0..n)
                    .filter(|&k| u64::from(off) + 4 * k as u64 + 4 <= 8)
                    .collect();
                let at = |k: usize| BASE + u64::from(off) + 4 * k as u64;
                let what = format!("{name} at {off:#x}");
                if name.contains("_load_") {
                    let got: Vec<u32> = (0..n).map(|k| m.wave.v[4 + k][0]).collect();
                    let want: Vec<u32> = (0..n)
                        .map(|k| if fits.contains(&k) { word(at(k)) } else { 0 })
                        .collect();
                    assert!(
                        got == want,
                        "{what}: loaded {got:x?}, want each dword or 0: {want:x?}"
                    );
                } else {
                    let got: Vec<u64> = m.fx.writes.keys().copied().collect();
                    let want: Vec<u64> = fits
                        .iter()
                        .flat_map(|&k| (0..4).map(move |b| at(k) + b))
                        .collect();
                    assert!(got == want, "{what}: wrote {got:x?}, want {want:x?}");
                }
                for &(_, addr, _) in &m.fx.loads {
                    assert!(
                        (BASE..=BASE + 4).contains(&addr),
                        "{what} reads {addr:#x}, past va + 8"
                    );
                }
            }
        }
    }
}
