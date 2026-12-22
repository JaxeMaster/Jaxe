//! No 64-bit float anywhere: NVIDIA's compiler (620.85.02, Ada) refuses a pipeline where an f64-derived value
//! reaches an integer clamp to [-1, 1].

use super::builder::SpirvBuilder as Builder;
use super::lower::LoweringCtx;
use super::ops::*;

pub(crate) const TURNS_COSINE: u32 = 1;
pub(crate) const TURNS_HALF: u32 = 2;

fn ds_split(v: f64) -> (f32, f32) {
    let hi = v as f32;
    let lo = (v - f64::from(hi)) as f32;
    (hi, lo)
}

/// Taylor coefficients for `cos(2*pi*s)` and `sin(2*pi*s) / s` on `s in [0, 1/8]`,
/// split into double-single `(hi, lo)` pairs (zero `f64`, zero `u64`, zero 128-bit integer ops).
///
/// Relies on single-rounded `GLSL.std.450 Fma` (NVIDIA FFMA / AMD V_FMA_F32) and f32 RNE.
/// Stays within 1 ULP of `turns_fixed` across all normal f32 angles. In `(0, 1/8]`,
/// 362 reduced arguments differ by 1 ULP (65 sine, 297 cosine).
/// The helper rounds `TURNS_HALF` results to `f16` RNE so callers under 16-bit
/// `RoundingModeRTZ` convert losslessly.
fn turns_ds_coeffs() -> ([(f32, f32); 7], [(f32, f32); 7]) {
    let tau = std::f64::consts::TAU;
    let mut fact = 1.0f64;
    let mut pow = 1.0f64;
    let mut cos_c = [(0.0f32, 0.0f32); 7];
    let mut sin_c = [(0.0f32, 0.0f32); 7];
    for k in 0..7 {
        let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
        if k > 0 {
            fact *= (2 * k - 1) as f64 * (2 * k) as f64;
            pow *= tau * tau;
        }
        cos_c[k] = ds_split(sign * pow / fact);
        sin_c[k] = ds_split(sign * pow * tau / (fact * (2 * k + 1) as f64));
    }
    (cos_c, sin_c)
}

struct Emit<'b> {
    b: &'b mut Builder,
    u32_ty: u32,
    bool_ty: u32,
    f32_ty: u32,
}

impl Emit<'_> {
    fn c(&mut self, v: u32) -> u32 {
        self.b.const_u32(v)
    }
    fn op(&mut self, op: u32, a: u32, b: u32) -> u32 {
        let t = self.u32_ty;
        self.b.emit_res(op, t, &[a, b])
    }
    fn test(&mut self, op: u32, a: u32, b: u32) -> u32 {
        let t = self.bool_ty;
        self.b.emit_res(op, t, &[a, b])
    }
    fn fop(&mut self, op: u32, a: u32, b: u32) -> u32 {
        let t = self.f32_ty;
        self.b.emit_res(op, t, &[a, b])
    }
    fn fma(&mut self, a: u32, b: u32, c: u32) -> u32 {
        self.b.glsl(self.f32_ty, GLSL_FMA, &[a, b, c])
    }
    fn two_prod(&mut self, a: u32, b: u32) -> (u32, u32) {
        let p = self.fop(OP_F_MUL, a, b);
        let np = self.b.emit_res(OP_F_NEGATE, self.f32_ty, &[p]);
        let e = self.fma(a, b, np);
        (p, e)
    }
    fn pick_f(&mut self, cond: u32, a: f32, b: f32) -> u32 {
        let ca = self.b.const_f32(a);
        let cb = self.b.const_f32(b);
        self.b.select(self.f32_ty, cond, ca, cb)
    }

    fn body(&mut self, angle: u32, flags: u32) -> u32 {
        let (u32_ty, bool_ty, f32_ty) = (self.u32_ty, self.bool_ty, self.f32_ty);
        let zero = self.c(0);
        let cos_flag = self.c(TURNS_COSINE);
        let half_flag = self.c(TURNS_HALF);
        let cosine = self.op(OP_BITWISE_AND, flags, cos_flag);
        let cosine = self.test(OP_I_NOT_EQUAL, cosine, zero);
        let half = self.op(OP_BITWISE_AND, flags, half_flag);
        let half = self.test(OP_I_NOT_EQUAL, half, zero);

        let whole = self.b.glsl(f32_ty, GLSL_ROUND_EVEN, &[angle]);
        let turn = self.fop(OP_F_SUB, angle, whole);
        let size = self.b.glsl(f32_ty, GLSL_F_ABS, &[turn]);
        let (eighth, quarter, three_eighths, half_turn, fzero) = (
            self.b.const_f32(0.125),
            self.b.const_f32(0.25),
            self.b.const_f32(0.375),
            self.b.const_f32(0.5),
            self.b.const_f32(0.0),
        );
        let near = self.b.emit_res(OP_F_ORD_LESS_THAN_EQUAL, bool_ty, &[size, eighth]);
        let middle = self.b.emit_res(OP_F_ORD_LESS_THAN, bool_ty, &[size, three_eighths]);
        let not_near = self.b.emit_res(OP_LOGICAL_NOT, bool_ty, &[near]);
        let middle = self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[not_near, middle]);
        let left = self.fop(OP_F_SUB, quarter, size);
        let left_size = self.b.glsl(f32_ty, GLSL_F_ABS, &[left]);
        let rest = self.fop(OP_F_SUB, half_turn, size);
        let n = self.b.select(f32_ty, middle, left_size, rest);
        let n = self.b.select(f32_ty, near, size, n);
        let other = self.b.emit_res(OP_LOGICAL_NOT, bool_ty, &[cosine]);
        let use_cos = self.b.select(bool_ty, middle, other, cosine);

        // For tiny angles (< 2^-27), n^2 < 2^-54 so higher Taylor terms cannot affect f32
        // rounding (even at double-single precision) and squaring n directly would produce
        // subnormal intermediates in the polynomial. Zero the squaring operand before two_prod
        // and scale s up by 2^56 during the final product so every intermediate stays strictly
        // normal (or exact zero) across all f32 exponents.
        let tiny_cut = self.b.const_f32_bits(0x3200_0000); // 2^-27
        let scale_up = self.b.const_f32_bits(0x5b80_0000); // 2^56
        let scale_dn = self.b.const_f32_bits(0x2380_0000); // 2^-56
        let small = self.b.emit_res(OP_F_ORD_LESS_THAN, bool_ty, &[n, tiny_cut]);
        let n_up = self.fop(OP_F_MUL, n, scale_up);
        let s_scaled = self.b.select(f32_ty, small, n_up, n);
        let u_arg = self.b.select(f32_ty, small, fzero, n);
        let u = self.two_prod(u_arg, u_arg);

        let (cos_c, sin_c) = turns_ds_coeffs();
        let mut q = self.pick_f(use_cos, cos_c[6].0, sin_c[6].0);
        for k in (3..=5).rev() {
            let ck = self.pick_f(use_cos, cos_c[k].0, sin_c[k].0);
            q = self.fma(q, u.0, ck);
        }

        // The coefficients alternate and |c[k+1]/c[k]| <= 20. With u <= 1/64,
        // |q * u.0| <= 20/64 * |hi| and the signs oppose, so hi - sum is exact
        // by Sterbenz's lemma. Two FMAs recover the residual of the fused sum
        // and fold in the low part of u.
        let mut error: Option<u32> = None;
        for k in (0..=2).rev() {
            let hi = self.pick_f(use_cos, cos_c[k].0, sin_c[k].0);
            let lo = self.pick_f(use_cos, cos_c[k].1, sin_c[k].1);
            let sum = self.fma(q, u.0, hi);
            let diff = self.fop(OP_F_SUB, hi, sum);
            let residual = self.fma(q, u.0, diff);
            let residual = self.fma(q, u.1, residual);
            let local = self.fop(OP_F_ADD, residual, lo);
            error = Some(error.map_or(local, |prev| self.fma(prev, u.0, local)));
            q = sum;
        }
        let error = error.expect("three compensated Horner steps");

        let cos_val = self.fop(OP_F_ADD, q, error);
        let (sp, sep) = self.two_prod(s_scaled, q);
        let slo = self.fma(s_scaled, error, sep);
        let sin_raw = self.fop(OP_F_ADD, sp, slo);
        let sin_dn = self.fop(OP_F_MUL, sin_raw, scale_dn);
        let sin_val = self.b.select(f32_ty, small, sin_dn, sin_raw);
        let v_raw = self.b.select(f32_ty, use_cos, cos_val, sin_val);

        // Flush subnormal f32 results without 0x7f80_0000 mask (f16 keeps its subnormals).
        let v_bits = self.b.bitcast(u32_ty, v_raw);
        let mag_mask = self.c(0x7fff_ffff);
        let flt_min = self.c(0x0080_0000);
        let v_mag = self.op(OP_BITWISE_AND, v_bits, mag_mask);
        let v_sub = self.test(OP_U_LESS_THAN, v_mag, flt_min);
        let not_half = self.b.emit_res(OP_LOGICAL_NOT, bool_ty, &[half]);
        let do_flush = self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[v_sub, not_half]);
        let v_f32 = self.b.select(f32_ty, do_flush, fzero, v_raw);

        // For `TURNS_HALF`, round the non-negative magnitude `v_raw in [0, 1]` to an exact `f16`
        // RNE value in `f32` so a caller declaring 16-bit `RoundingModeRTZ` converts it losslessly:
        // - Normal f16 (`>= 2^-14`): round mantissa bit 12 with ties-to-even in `u32`.
        // - Subnormal f16 (`< 2^-14`): `(v_raw + 0.5) - 0.5` snaps to the exact `2^-24` f16 grid
        //   under f32 RNE (`NoContraction`), carrying `2^-14 - 2^-25` cleanly up to `2^-14`.
        let c13 = self.c(13);
        let one = self.c(1);
        let round_bias = self.c(0x0fff);
        let keep_f16 = self.c(!0x1fff);
        let f16_min = self.c(0x3880_0000); // 2^-14
        let lsb_shift = self.op(OP_SHIFT_RIGHT_LOGICAL, v_bits, c13);
        let lsb = self.op(OP_BITWISE_AND, lsb_shift, one);
        let add_bias = self.op(OP_I_ADD, v_bits, round_bias);
        let rounded_bits = self.op(OP_I_ADD, add_bias, lsb);
        let norm_f16_bits = self.op(OP_BITWISE_AND, rounded_bits, keep_f16);
        let norm_f16 = self.b.bitcast(f32_ty, norm_f16_bits);
        let sub_up = self.fop(OP_F_ADD, v_raw, half_turn);
        let sub_f16 = self.fop(OP_F_SUB, sub_up, half_turn);
        let is_f16_sub = self.test(OP_U_LESS_THAN, v_bits, f16_min);
        let v_f16 = self.b.select(f32_ty, is_f16_sub, sub_f16, norm_f16);
        let v = self.b.select(f32_ty, half, v_f16, v_f32);

        let v_set = self.b.emit_res(OP_F_ORD_NOT_EQUAL, bool_ty, &[v, fzero]);
        let turn_neg = self.b.emit_res(OP_F_ORD_LESS_THAN, bool_ty, &[turn, fzero]);
        let left_neg = self.b.emit_res(OP_F_ORD_LESS_THAN, bool_ty, &[left, fzero]);
        let far = self.b.emit_res(OP_LOGICAL_NOT, bool_ty, &[near]);
        let not_middle = self.b.emit_res(OP_LOGICAL_NOT, bool_ty, &[middle]);
        let far = self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[far, not_middle]);
        let cos_neg = self.b.select(bool_ty, middle, left_neg, far);
        let no = self.b.const_bool(false);
        let cos_neg = self.b.select(bool_ty, near, no, cos_neg);
        let neg = self.b.select(bool_ty, cosine, cos_neg, turn_neg);
        let neg = self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[neg, v_set]);
        let negated = self.b.emit_res(OP_F_NEGATE, f32_ty, &[v]);
        let v = self.b.select(f32_ty, neg, negated, v);
        let angle_zero = self.b.emit_res(OP_F_ORD_EQUAL, bool_ty, &[angle, fzero]);
        let sine_asked = self.b.emit_res(OP_LOGICAL_NOT, bool_ty, &[cosine]);
        let sine_of_zero = self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[sine_asked, angle_zero]);
        let v = self.b.select(f32_ty, sine_of_zero, angle, v);
        let inf = self.b.emit_res(OP_IS_INF, bool_ty, &[angle]);
        let nan = self.b.const_f32(f32::NAN);
        self.b.select(f32_ty, inf, nan, v)
    }
}

fn emit(b: &mut Builder) -> Emit<'_> {
    let (u32_ty, bool_ty, f32_ty) = (b.ty_u32(), b.ty_bool(), b.ty_f32());
    Emit { b, u32_ty, bool_ty, f32_ty }
}

pub(crate) fn write_turns_inline(b: &mut Builder, angle: u32, flags: u32) -> u32 {
    emit(b).body(angle, flags)
}

pub(crate) fn write_turns_function(b: &mut Builder) -> u32 {
    let (u32_ty, f32_ty) = (b.ty_u32(), b.ty_f32());
    let (interrupted, params) = b.begin_helper_function("turns", f32_ty, &[f32_ty, u32_ty], FUNC_CONTROL_NONE);
    let r = emit(b).body(params[0], params[1]);
    b.ret_val(r);
    let function = b.end_helper_function(interrupted);
    b.name(function, "turns");
    function
}

impl LoweringCtx<'_> {
    pub(crate) fn turns_function(&mut self) -> u32 {
        if let Some(function) = self.turns_fn {
            return function;
        }
        // Reads no register or cached value, and `begin_helper_function` restores the entry body, so its cache stays.
        let function = write_turns_function(&mut self.b);
        self.turns_fn = Some(function);
        function
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spirv::builder::StructKind;

    /// Compute kernel: `data[i]` (`base + i` when `flags` has no bit 4) is the angle's f32 bits, replaced by the result; push constants `(base, flags)`, buffer at set 0 binding 0.
    pub(crate) fn kernel() -> Vec<u32> {
        let mut b = Builder::new(EXEC_MODEL_GL_COMPUTE, "main");
        let (u32_ty, f32_ty, bool_ty) = (b.ty_u32(), b.ty_f32(), b.ty_bool());
        let function = write_turns_function(&mut b);
        let words = b.ty_runtime_array(u32_ty);
        b.decorate(words, DEC_ARRAY_STRIDE, &[4]);
        let block = b.ty_struct(vec![words], StructKind::PhysBufBlock(0x7475_726e));
        b.decorate(block, DEC_BLOCK, &[]);
        b.member_decorate(block, 0, DEC_OFFSET, &[0]);
        const SC_STORAGE_BUFFER: u32 = 12;
        let block_ptr = b.ty_ptr(SC_STORAGE_BUFFER, block);
        let data = b.global_var(block_ptr, SC_STORAGE_BUFFER);
        b.decorate(data, DEC_DESCRIPTOR_SET, &[0]);
        b.decorate(data, DEC_BINDING, &[0]);
        b.add_interface_var(data);
        let push = b.ty_struct(vec![u32_ty, u32_ty], StructKind::PhysBufBlock(0x7475_7270));
        b.decorate(push, DEC_BLOCK, &[]);
        b.member_decorate(push, 0, DEC_OFFSET, &[0]);
        b.member_decorate(push, 1, DEC_OFFSET, &[4]);
        let push_ptr = b.ty_ptr(SC_PUSH_CONSTANT, push);
        let push_var = b.global_var(push_ptr, SC_PUSH_CONSTANT);
        b.add_interface_var(push_var);
        let uvec3 = b.ty_uvec3();
        let id_ptr = b.ty_ptr(SC_INPUT, uvec3);
        let id = b.global_var(id_ptr, SC_INPUT);
        b.decorate(id, DEC_BUILTIN, &[BUILTIN_GLOBAL_INVOCATION_ID]);
        b.add_interface_var(id);
        b.add_execution_mode(EXEC_MODE_LOCAL_SIZE, &[64, 1, 1]);

        let entry = b.alloc_id();
        b.enter_entry_block(entry);
        let (zero, one, four) = (b.const_u32(0), b.const_u32(1), b.const_u32(4));
        let gid = b.load(uvec3, id);
        let i = b.composite_extract(u32_ty, gid, 0);
        let u32_push = b.ty_ptr(SC_PUSH_CONSTANT, u32_ty);
        let base = b.access_chain(u32_push, push_var, &[zero]);
        let base = b.load(u32_ty, base);
        let flags = b.access_chain(u32_push, push_var, &[one]);
        let flags = b.load(u32_ty, flags);
        let u32_data = b.ty_ptr(SC_STORAGE_BUFFER, u32_ty);
        let slot = b.access_chain(u32_data, data, &[zero, i]);
        let given = b.load(u32_ty, slot);
        let counted = b.emit_res(OP_I_ADD, u32_ty, &[base, i]);
        let from_data = b.emit_res(OP_BITWISE_AND, u32_ty, &[flags, four]);
        let from_data = b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[from_data, zero]);
        let bits = b.select(u32_ty, from_data, given, counted);
        // As the lowering does: a subnormal f32 angle is a zero.
        let (exponent, sign) = (b.const_u32(0x7f80_0000), b.const_u32(0x8000_0000));
        let field = b.emit_res(OP_BITWISE_AND, u32_ty, &[bits, exponent]);
        let small = b.emit_res(OP_I_EQUAL, bool_ty, &[field, zero]);
        let signed_zero = b.emit_res(OP_BITWISE_AND, u32_ty, &[bits, sign]);
        let half = b.const_u32(TURNS_HALF);
        let is_half = b.emit_res(OP_BITWISE_AND, u32_ty, &[flags, half]);
        let is_half = b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[is_half, zero]);
        let flush = small;
        let not_half = b.emit_res(OP_LOGICAL_NOT, bool_ty, &[is_half]);
        let flush = b.emit_res(OP_LOGICAL_AND, bool_ty, &[flush, not_half]);
        let bits = b.select(u32_ty, flush, signed_zero, bits);
        let angle = b.bitcast(f32_ty, bits);
        let mode = b.const_u32(TURNS_COSINE | TURNS_HALF);
        let mode = b.emit_res(OP_BITWISE_AND, u32_ty, &[flags, mode]);
        let r = b.func_call(f32_ty, function, &[angle, mode]);
        let r = b.bitcast(u32_ty, r);
        b.store(slot, r);
        b.ret();
        b.finish(entry)
    }

    #[test]
    fn the_turns_kernel_is_valid_spirv() {
        use crate::spirv::tests::{assert_spirv_valid, words_to_bytes};
        assert_spirv_valid(&words_to_bytes(&kernel()));
    }
}
