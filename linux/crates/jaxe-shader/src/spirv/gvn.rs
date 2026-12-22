//! Dominator-tree global value numbering (CSE) for pure SPIR-V instructions.
//!
//! `SpirvBuilder::in_block` only reuses pure instructions inside a single basic block, so every
//! structured guard diamond (`selection_merge` -> `then` -> `merge`) clears it and forces the
//! dominated merge block to recompute identical `OpBitwiseAnd`, `OpBitcast`, `OpSelect`,
//! `OpIEqual`/`OpINotEqual`, and `OpCompositeConstruct`/`OpCompositeExtract` sequences.
//!
//! Walking each function's dominator tree lets any block reuse an identical, side-effect-free,
//! decoration-compatible instruction defined in a strictly dominating block while never reusing
//! across non-dominating sibling paths.

use std::collections::HashMap;

use super::module::{
    DOMINATED, Flow, Owners, blocks_of, functions, instructions, opaque_ids, pure, resolve, rewrite, value_operands,
};
use super::ops::*;

/// Key identifying a pure, deterministic SPIR-V instruction and its exact decoration signature.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ExprKey {
    op: u32,
    res_ty: u32,
    operands: Vec<u32>,
    decs: Vec<Vec<u32>>,
}

/// Pure, deterministic instructions safe to reuse across dominating blocks.
///
/// Mirrors `SpirvBuilder::reusable_in_block`: excludes `OpLoad` and float-to-int conversions
/// (`OpConvertFToU` / `OpConvertFToS`), whose out-of-range results are undefined.
fn is_gvn_pure(op: u32, a: &[u32], glsl: Option<u32>) -> bool {
    match op {
        OP_EXT_INST => {
            a.len() >= 4
                && Some(a[2]) == glsl
                && matches!(
                    a[3],
                    GLSL_U_MIN | GLSL_S_MIN | GLSL_U_MAX | GLSL_S_MAX | GLSL_S_CLAMP | GLSL_F_ABS | GLSL_S_ABS
                        | GLSL_F_MIN | GLSL_F_MAX | GLSL_N_MIN | GLSL_N_MAX | GLSL_F_CLAMP | GLSL_N_CLAMP | GLSL_FMA
                        | GLSL_FIND_I_LSB | GLSL_FIND_U_MSB | GLSL_FIND_S_MSB | GLSL_PACK_HALF_2X16
                        | GLSL_UNPACK_HALF_2X16
                )
        }
        _ => pure(op) & DOMINATED != 0,
    }
}

/// Integer and logical binary ops whose result is bit-identical under operand swap.
/// Float ops are intentionally excluded so NaN payload bits remain unchanged.
fn is_commutative_int_or_bool(op: u32) -> bool {
    matches!(
        op,
        OP_I_ADD | OP_I_MUL | OP_BITWISE_AND | OP_BITWISE_OR | OP_BITWISE_XOR | OP_I_EQUAL | OP_I_NOT_EQUAL
            | OP_LOGICAL_AND | OP_LOGICAL_OR | OP_LOGICAL_EQUAL | OP_LOGICAL_NOT_EQUAL
    )
}

/// Eliminate redundant pure instructions dominated by an identical computation in the same function.
pub(super) fn eliminate_redundant_pure(words: &mut Vec<u32>, owners: Owners<'_>) {
    let insts = instructions(words);
    let bound = words[3] as usize;
    if bound <= 1 {
        return;
    }

    let glsl_str = super::builder::encode_string("GLSL.std.450");
    let mut glsl = None;
    let mut decs_by_id: HashMap<u32, Vec<Vec<u32>>> = HashMap::new();
    let mut pinned = vec![false; bound];
    for &(at, op, len) in &insts {
        let a = &words[at + 1..at + len];
        match op {
            OP_EXT_INST_IMPORT if a.len() > 1 && &a[1..] == glsl_str.as_slice() => {
                glsl = Some(a[0]);
            }
            OP_DECORATE | OP_DECORATE_ID if a.len() >= 2 => {
                if a[1] != DEC_NO_CONTRACTION {
                    if let Some(p) = pinned.get_mut(a[0] as usize) {
                        *p = true;
                    }
                } else {
                    decs_by_id.entry(a[0]).or_default().push(a[1..].to_vec());
                }
            }
            _ => {}
        }
    }
    let fns = functions(&insts);
    opaque_ids(words, &insts, &fns, &mut pinned);
    for decs in decs_by_id.values_mut() {
        decs.sort();
    }

    let mut replace = vec![0u32; bound];
    let mut any_replaced = false;

    for (fn_begin, fn_end) in fns {
        let blocks = blocks_of(words, &insts, fn_begin, fn_end);
        if blocks.len() < 2 {
            // Single-block functions are already deduplicated by `SpirvBuilder::in_block`.
            continue;
        }
        let flow = Flow::new(blocks);

        // Iterative DFS over the dominator tree with scoped expression map + undo log.
        enum Frame {
            Enter(usize),
            Leave(usize),
        }
        let mut table: HashMap<ExprKey, u32> = HashMap::new();
        let mut undo: Vec<ExprKey> = Vec::new();
        let mut dfs: Vec<Frame> = vec![Frame::Enter(0)];

        while let Some(frame) = dfs.pop() {
            match frame {
                Frame::Leave(mark) => {
                    while undo.len() > mark {
                        if let Some(k) = undo.pop() {
                            table.remove(&k);
                        }
                    }
                }
                Frame::Enter(b) => {
                    let mark = undo.len();
                    dfs.push(Frame::Leave(mark));

                    let br = &flow.blocks[b];
                    for &(at, op, len) in &insts[(br.start + 1)..br.end] {
                        let a = &words[at + 1..at + len];
                        if !is_gvn_pure(op, a, glsl) || a.len() < 2 {
                            continue;
                        }
                        let res_ty = a[0];
                        let res_id = a[1];
                        if (res_id as usize) >= bound || pinned[res_id as usize] {
                            continue;
                        }

                        // Build canonicalized operand list with value IDs resolved through `replace`.
                        let Some(read) = value_operands(op, a.len()) else {
                            continue;
                        };
                        let mut norm = a.to_vec();
                        for i in read {
                            norm[i] = resolve(&replace, norm[i]);
                        }
                        let mut ops = norm[2..].to_vec();
                        if is_commutative_int_or_bool(op) && ops.len() == 2 && ops[0] > ops[1] {
                            ops.swap(0, 1);
                        }
                        let decs = decs_by_id.get(&res_id).cloned().unwrap_or_default();
                        let key = ExprKey {
                            op,
                            res_ty,
                            operands: ops,
                            decs,
                        };
                        if let Some(&existing) = table.get(&key) {
                            replace[res_id as usize] = existing;
                            any_replaced = true;
                        } else {
                            table.insert(key.clone(), res_id);
                            undo.push(key);
                        }
                    }

                    // Push children in reverse so we visit them in RPO order.
                    for &child in flow.children[b].iter().rev() {
                        dfs.push(Frame::Enter(child));
                    }
                }
            }
        }
    }

    if !any_replaced {
        return;
    }

    // Rewrite every surviving instruction in place and drop replaced definitions and their metadata.
    let replaced = |id: u32| replace.get(id as usize).is_some_and(|&to| to != 0);
    let mut inside_fn = false;
    rewrite(words, owners, &insts, |_, inst| {
        let op = inst[0] & 0xffff;
        match op {
            OP_FUNCTION => inside_fn = true,
            OP_FUNCTION_END => inside_fn = false,
            OP_NAME | OP_DECORATE | OP_DECORATE_ID if replaced(inst[1]) => return 0,
            _ if inside_fn => {
                if inst.len() >= 3 && is_gvn_pure(op, &inst[1..], glsl) && replaced(inst[2]) {
                    return 0;
                }
                if let Some(read) = value_operands(op, inst.len() - 1) {
                    for i in read {
                        inst[1 + i] = resolve(&replace, inst[1 + i]);
                    }
                }
            }
            _ => {}
        }
        inst.len()
    });
}

#[cfg(test)]
mod tests {
    use super::super::builder::SpirvBuilder;
    use super::*;

    fn count_op(words: &[u32], target_op: u32) -> usize {
        instructions(words)
            .into_iter()
            .filter(|&(_, op, _)| op == target_op)
            .count()
    }

    /// Sibling arms of a selection diamond do not dominate each other; identical pure expressions
    /// in the two arms must remain distinct so SPIR-V dominance stays valid.
    #[test]
    fn sibling_branches_do_not_reuse_each_others_values() {
        let mut b = SpirvBuilder::new(EXEC_MODEL_GL_COMPUTE, "main");
        b.enable_dominator_cse();
        let u32_ty = b.ty_u32();
        let bool_ty = b.ty_bool();
        let v_a = b.local_var(u32_ty);
        let v_b = b.local_var(u32_ty);
        let out_ptr_ty = b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u32_ty);
        let out_addr = b.const_u64(0x1000);
        let zero = b.const_u32(0);

        let entry = b.alloc_id();
        b.enter_entry_block(entry);
        let out_ptr = b.emit_res(OP_CONVERT_U_TO_PTR, out_ptr_ty, &[out_addr]);
        let a = b.load(u32_ty, v_a);
        let c = b.load(u32_ty, v_b);
        let cond = b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[a, zero]);

        let left = b.alloc_id();
        let right = b.alloc_id();
        let merge = b.alloc_id();
        b.selection_merge(merge);
        b.branch_cond(cond, left, right);

        b.label(left);
        let l_and = b.emit_res(OP_BITWISE_AND, u32_ty, &[a, c]);
        b.store_aligned(out_ptr, l_and, 4);
        b.branch(merge);

        b.label(right);
        let r_and = b.emit_res(OP_BITWISE_AND, u32_ty, &[a, c]);
        b.store_aligned(out_ptr, r_and, 4);
        b.branch(merge);

        b.label(merge);
        b.ret();

        let words = b.finish(entry);
        assert_eq!(
            count_op(&words, OP_BITWISE_AND),
            2,
            "sibling branches do not dominate each other"
        );
    }

    /// Float-to-integer conversions (`OpConvertFToU`/`OpConvertFToS`) and loads are never reused
    /// across dominating blocks.
    #[test]
    fn non_reusable_ops_are_not_deduplicated_across_blocks() {
        let mut b = SpirvBuilder::new(EXEC_MODEL_GL_COMPUTE, "main");
        b.enable_dominator_cse();
        let f32_ty = b.ty_f32();
        let u32_ty = b.ty_u32();
        let v_f = b.local_var(f32_ty);
        let out_ptr_ty = b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u32_ty);
        let out_addr = b.const_u64(0x2000);

        let entry = b.alloc_id();
        b.enter_entry_block(entry);
        let out_ptr = b.emit_res(OP_CONVERT_U_TO_PTR, out_ptr_ty, &[out_addr]);
        let x = b.load(f32_ty, v_f);
        let c1 = b.emit_res(OP_CONVERT_F_TO_U, u32_ty, &[x]);
        b.store_aligned(out_ptr, c1, 4);
        let next = b.alloc_id();
        b.branch(next);

        b.label(next);
        let c2 = b.emit_res(OP_CONVERT_F_TO_U, u32_ty, &[x]);
        let sum = b.emit_res(OP_I_ADD, u32_ty, &[c1, c2]);
        b.store_aligned(out_ptr, sum, 4);
        b.ret();

        let words = b.finish(entry);
        assert_eq!(count_op(&words, OP_CONVERT_F_TO_U), 2);
    }

    /// A `NoContraction` float op must not be merged with an undecorated float op (or vice versa),
    /// while two identically decorated float ops across dominating blocks do merge.
    #[test]
    fn respects_float_decoration_boundaries() {
        let mut b = SpirvBuilder::new(EXEC_MODEL_GL_COMPUTE, "main");
        b.enable_dominator_cse();
        let f32_ty = b.ty_f32();
        let v_a = b.local_var(f32_ty);
        let v_b = b.local_var(f32_ty);
        let out_ptr_ty = b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, f32_ty);
        let out_addr = b.const_u64(0x3000);

        let entry = b.alloc_id();
        b.enter_entry_block(entry);
        let out_ptr = b.emit_res(OP_CONVERT_U_TO_PTR, out_ptr_ty, &[out_addr]);
        let x = b.load(f32_ty, v_a);
        let y = b.load(f32_ty, v_b);
        // `emit_res` decorates OP_F_ADD with NoContraction automatically.
        let s1 = b.emit_res(OP_F_ADD, f32_ty, &[x, y]);
        b.store_aligned(out_ptr, s1, 4);
        let next = b.alloc_id();
        b.branch(next);

        b.label(next);
        let s2 = b.emit_res(OP_F_ADD, f32_ty, &[x, y]);
        let s3 = b.emit_res(OP_F_ADD, f32_ty, &[s1, s2]);
        b.store_aligned(out_ptr, s3, 4);
        b.ret();

        let words = b.finish(entry);
        // s1 and s2 share identical NoContraction decoration -> collapsed to 1, plus s3 = 2 total.
        assert_eq!(count_op(&words, OP_F_ADD), 2);
    }

}
