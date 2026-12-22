//! Pruned-SSA promotion of non-address-taken `Function`-storage-class variables (`#1551` / `U80m`).
//!
//! `jaxe-shader` allocates `Function`-scope `OpVariable` slots for VGPRs, SGPRs, and lowering
//! temporaries. On NVIDIA targets, keeping hundreds of `Function` variables and tens of thousands
//! of `OpLoad`/`OpStore` instructions forces the driver to reconstruct SSA and run register
//! allocation over large dead-store / variable graphs.
//!
//! This pass promotes every undecorated, non-address-taken `Function` variable accessed solely
//! through plain `OpLoad`/`OpStore` into pruned SSA `OpPhi` values (using exact backward liveness
//! and Cooper-Harvey-Kennedy dominance frontiers) and removes all promoted `OpLoad`, `OpStore`,
//! and `OpVariable` instructions — including write-only variables that need zero `OpPhi`s.

use std::collections::HashMap;

use super::module::{Flow, Owners, blocks_of, functions, instructions, opaque_ids, resolve, value_operands, values};
use super::ops::*;

struct CandidateVar {
    var_id: u32,
    var_k: usize,
    pointee_ty: u32,
    init_id: Option<u32>,
    eligible: bool,
    load_count: u32,
}

struct PendingPhi {
    phi_id: u32,
    res_ty: u32,
    var_live_idx: usize,
    incomings: Vec<(u32, u32)>, // (val_id, pred_label)
    dropped: bool,
}

#[inline]
fn bit_get(bits: &[u64], idx: usize) -> bool {
    (bits[idx / 64] & (1u64 << (idx % 64))) != 0
}

#[inline]
fn bit_set(bits: &mut [u64], idx: usize) {
    bits[idx / 64] |= 1u64 << (idx % 64);
}

/// Promote undecorated, non-address-taken `Function` variables to pruned SSA `OpPhi` values and
/// drop all promoted `OpLoad`, `OpStore`, and `OpVariable` instructions.
pub(super) fn promote_function_vars(words: &mut Vec<u32>, owners: Owners<'_>, preserve_loop_vars: bool) {
    let insts = instructions(words);
    let initial_bound = words[3] as usize;
    if initial_bound <= 1 {
        return;
    }

    let mut ptr_pointee: HashMap<u32, u32> = HashMap::new();
    let mut decorated = vec![false; initial_bound];
    let mut pinned = vec![false; initial_bound];
    for &(at, op, len) in &insts {
        let a = &words[at + 1..at + len];
        match op {
            OP_TYPE_POINTER if a.len() >= 3 => {
                ptr_pointee.insert(a[0], a[2]);
            }
            OP_DECORATE | OP_DECORATE_ID if !a.is_empty() => {
                if let Some(d) = decorated.get_mut(a[0] as usize) {
                    *d = true;
                }
            }
            _ => {}
        }
    }
    let fns = functions(&insts);
    opaque_ids(words, &insts, &fns, &mut pinned);

    let mut next_id = words[3];
    let mut replace = vec![0u32; initial_bound];
    let mut drop_inst = vec![false; insts.len()];
    let mut dropped_ids = vec![false; initial_bound];
    let mut label_phis: HashMap<usize, Vec<PendingPhi>> = HashMap::new();
    let mut any_changed = false;

    for (fn_begin, fn_end) in fns {
        let blocks = blocks_of(words, &insts, fn_begin, fn_end);
        if blocks.is_empty() {
            continue;
        }
        let nblk = blocks.len();
        let flow = Flow::new(blocks);
        let df = flow.frontiers();
        let Flow { blocks, rpo, reachable, children: dom_children, .. } = flow;
        let blocked_phis: Vec<bool> = blocks
            .iter()
            .map(|b| {
                b.preds.iter().any(|&p| !reachable[p])
                    || preserve_loop_vars
                        && insts[b.start..b.end]
                            .iter()
                            .any(|&(_, op, _)| op == OP_LOOP_MERGE)
            })
            .collect();

        // Collect Function-scope OpVariable candidates from entry block 0.
        let mut cands: Vec<CandidateVar> = Vec::new();
        let mut var_to_cand: HashMap<u32, usize> = HashMap::new();
        for (offset, &(at, op, len)) in insts[(blocks[0].start + 1)..blocks[0].end].iter().enumerate() {
            let k = blocks[0].start + 1 + offset;
            if op != OP_VARIABLE {
                continue;
            }
            let a = &words[at + 1..at + len];
            if a.len() < 3 || a.len() > 4 || a[2] != SC_FUNCTION {
                continue;
            }
            let ptr_ty = a[0];
            let var_id = a[1];
            let Some(&pointee_ty) = ptr_pointee.get(&ptr_ty) else {
                continue;
            };
            if (var_id as usize) >= initial_bound
                || decorated[var_id as usize]
                || pinned[var_id as usize]
            {
                continue;
            }
            let init_id = a.get(3).copied();
            let idx = cands.len();
            cands.push(CandidateVar {
                var_id,
                var_k: k,
                pointee_ty,
                init_id,
                eligible: true,
                load_count: 0,
            });
            var_to_cand.insert(var_id, idx);
        }
        if cands.is_empty() {
            continue;
        }

        // Verify every use of every candidate inside the function.
        for (bi, blk) in blocks.iter().enumerate() {
            for &(at, op, len) in &insts[(blk.start + 1)..blk.end] {
                let a = &words[at + 1..at + len];
                match op {
                    OP_VARIABLE => {}
                    OP_LOAD if a.len() == 3 => {
                        let res_id = a[1];
                        let ptr = a[2];
                        if let Some(&ci) = var_to_cand.get(&ptr) {
                            if !reachable[bi]
                                || (res_id as usize) >= initial_bound
                                || decorated[res_id as usize]
                                || pinned[res_id as usize]
                                || res_id == ptr
                            {
                                cands[ci].eligible = false;
                            } else {
                                cands[ci].load_count += 1;
                            }
                        }
                    }
                    OP_STORE if a.len() == 2 => {
                        let ptr = a[0];
                        let val = a[1];
                        if let Some(&ci) = var_to_cand.get(&val) {
                            cands[ci].eligible = false;
                        }
                        if let Some(&ci) = var_to_cand.get(&ptr)
                            && !reachable[bi]
                        {
                            cands[ci].eligible = false;
                        }
                    }
                    _ => {
                        for w in values(op, a) {
                            if let Some(&ci) = var_to_cand.get(&w) {
                                cands[ci].eligible = false;
                            }
                        }
                    }
                }
            }
        }

        // Partition eligible candidates into write-only (no loads -> drop immediately) and live.
        let mut write_only_cands: Vec<usize> = Vec::new();
        let mut live_cands: Vec<usize> = Vec::new();
        let mut cand_to_live: Vec<usize> = vec![usize::MAX; cands.len()];
        for (ci, c) in cands.iter().enumerate() {
            if !c.eligible {
                continue;
            }
            if c.load_count == 0 {
                write_only_cands.push(ci);
            } else {
                cand_to_live[ci] = live_cands.len();
                live_cands.push(ci);
            }
        }

        // Drop all write-only / unused Function variables and their stores immediately.
        if !write_only_cands.is_empty() {
            let mut is_wo = vec![false; cands.len()];
            for &ci in &write_only_cands {
                is_wo[ci] = true;
                drop_inst[cands[ci].var_k] = true;
                dropped_ids[cands[ci].var_id as usize] = true;
                any_changed = true;
            }
            for blk in &blocks {
                for k in (blk.start + 1)..blk.end {
                    let (at, op, len) = insts[k];
                    if op == OP_STORE && len == 3 {
                        let ptr = words[at + 1];
                        if let Some(&ci) = var_to_cand.get(&ptr)
                            && is_wo[ci]
                        {
                            drop_inst[k] = true;
                        }
                    }
                }
            }
        }

        let m = live_cands.len();
        if m == 0 {
            continue;
        }

        // Exact per-variable backward liveness over reachable blocks.
        let wpb = m.div_ceil(64);
        let mut use_before_def = vec![0u64; nblk * wpb];
        let mut def_in = vec![0u64; nblk * wpb];
        let mut def_blocks: Vec<Vec<usize>> = vec![Vec::new(); m];

        for &bi in &rpo {
            let blk = &blocks[bi];
            let base = bi * wpb;
            for &(at, op, len) in &insts[(blk.start + 1)..blk.end] {
                if op == OP_LOAD && len == 4 {
                    let ptr = words[at + 3];
                    if let Some(&ci) = var_to_cand.get(&ptr) {
                        let li = cand_to_live[ci];
                        if li != usize::MAX && !bit_get(&def_in[base..base + wpb], li) {
                            bit_set(&mut use_before_def[base..base + wpb], li);
                        }
                    }
                } else if op == OP_STORE && len == 3 {
                    let ptr = words[at + 1];
                    if let Some(&ci) = var_to_cand.get(&ptr) {
                        let li = cand_to_live[ci];
                        if li != usize::MAX && !bit_get(&def_in[base..base + wpb], li) {
                            bit_set(&mut def_in[base..base + wpb], li);
                            def_blocks[li].push(bi);
                        }
                    }
                }
            }
        }

        let mut live_in = use_before_def.clone();
        let mut live_out = vec![0u64; nblk * wpb];
        let mut changed = true;
        while changed {
            changed = false;
            for &bi in rpo.iter().rev() {
                let base = bi * wpb;
                for &s in &blocks[bi].succs {
                    if !reachable[s] {
                        continue;
                    }
                    let sbase = s * wpb;
                    for w in 0..wpb {
                        live_out[base + w] |= live_in[sbase + w];
                    }
                }
                for w in 0..wpb {
                    let new_in = use_before_def[base + w] | (live_out[base + w] & !def_in[base + w]);
                    if new_in != live_in[base + w] {
                        live_in[base + w] = new_in;
                        changed = true;
                    }
                }
            }
        }

        // Disqualify any uninitialized live variable that is live-in at entry block 0.
        let mut live_active = vec![true; m];
        for (li, &ci) in live_cands.iter().enumerate() {
            if cands[ci].init_id.is_none() && bit_get(&live_in[0..wpb], li) {
                live_active[li] = false;
            }
        }

        // Pruned iterated dominance frontier OpPhi placement.
        let mut block_phi_vars: Vec<Vec<usize>> = vec![Vec::new(); nblk];
        let mut has_phi_mark = vec![0u32; nblk];
        let mut mark_gen = 0u32;
        let mut wl = Vec::new();

        for (li, &ci) in live_cands.iter().enumerate() {
            if !live_active[li] {
                continue;
            }
            mark_gen += 1;
            wl.clear();
            for &db in &def_blocks[li] {
                wl.push(db);
            }
            let mut placed: Vec<usize> = Vec::new();
            let mut ok = true;
            while let Some(b) = wl.pop() {
                for &y in &df[b] {
                    if has_phi_mark[y] == mark_gen {
                        continue;
                    }
                    if !bit_get(&live_in[y * wpb..(y + 1) * wpb], li) {
                        continue;
                    }
                    if blocked_phis[y] {
                        ok = false;
                        break;
                    }
                    has_phi_mark[y] = mark_gen;
                    placed.push(y);
                    if !bit_get(&def_in[y * wpb..(y + 1) * wpb], li) {
                        wl.push(y);
                    }
                }
                if !ok {
                    break;
                }
            }
            if !ok {
                live_active[li] = false;
            } else {
                // Keep variable order deterministic across all blocks.
                for y in placed {
                    block_phi_vars[y].push(li);
                }
                let _ = ci;
            }
        }

        if !live_active.iter().any(|&a| a) {
            continue;
        }

        // Allocate fresh OpPhi IDs per block in deterministic (block, var) order.
        let mut fn_phis: Vec<PendingPhi> = Vec::new();
        let mut block_phi_indices: Vec<Vec<usize>> = vec![Vec::new(); nblk];
        for (bi, vars) in block_phi_vars.iter().enumerate() {
            for &li in vars {
                let ci = live_cands[li];
                let phi_id = next_id;
                next_id += 1;
                let idx = fn_phis.len();
                fn_phis.push(PendingPhi {
                    phi_id,
                    res_ty: cands[ci].pointee_ty,
                    var_live_idx: li,
                    incomings: Vec::with_capacity(blocks[bi].preds.len()),
                    dropped: false,
                });
                block_phi_indices[bi].push(idx);
            }
        }
        if (next_id as usize) > replace.len() {
            replace.resize(next_id as usize, 0);
        }

        // Iterative dominator-tree DFS renaming with undo stack.
        let mut current_val: Vec<u32> = live_cands
            .iter()
            .map(|&ci| cands[ci].init_id.unwrap_or(0))
            .collect();
        let mut undo: Vec<(usize, u32)> = Vec::new();
        enum Frame {
            Enter(usize),
            Leave(usize),
        }
        let mut dfs: Vec<Frame> = vec![Frame::Enter(0)];

        while let Some(frame) = dfs.pop() {
            match frame {
                Frame::Leave(mark) => {
                    while undo.len() > mark {
                        if let Some((li, prev)) = undo.pop() {
                            current_val[li] = prev;
                        }
                    }
                }
                Frame::Enter(b) => {
                    let mark = undo.len();
                    dfs.push(Frame::Leave(mark));

                    for &pi in &block_phi_indices[b] {
                        let li = fn_phis[pi].var_live_idx;
                        let phi_id = fn_phis[pi].phi_id;
                        undo.push((li, current_val[li]));
                        current_val[li] = phi_id;
                    }

                    let blk = &blocks[b];
                    for k in (blk.start + 1)..blk.end {
                        let (at, op, len) = insts[k];
                        if op == OP_LOAD && len == 4 {
                            let res_id = words[at + 2];
                            let ptr = words[at + 3];
                            if let Some(&ci) = var_to_cand.get(&ptr) {
                                let li = cand_to_live[ci];
                                if li != usize::MAX && live_active[li] {
                                    let val = resolve(&replace, current_val[li]);
                                    debug_assert_ne!(val, 0, "live promoted load had undefined value");
                                    replace[res_id as usize] = val;
                                    drop_inst[k] = true;
                                    dropped_ids[res_id as usize] = true;
                                    any_changed = true;
                                }
                            }
                        } else if op == OP_STORE && len == 3 {
                            let ptr = words[at + 1];
                            let stored = words[at + 2];
                            if let Some(&ci) = var_to_cand.get(&ptr) {
                                let li = cand_to_live[ci];
                                if li != usize::MAX && live_active[li] {
                                    let val = resolve(&replace, stored);
                                    undo.push((li, current_val[li]));
                                    current_val[li] = val;
                                    drop_inst[k] = true;
                                    any_changed = true;
                                }
                            }
                        }
                    }

                    let b_lbl = blk.label;
                    for &s in &blk.succs {
                        for &pi in &block_phi_indices[s] {
                            let li = fn_phis[pi].var_live_idx;
                            let val = resolve(&replace, current_val[li]);
                            debug_assert_ne!(val, 0, "pruned phi incoming had undefined value");
                            fn_phis[pi].incomings.push((val, b_lbl));
                        }
                    }

                    for &child in dom_children[b].iter().rev() {
                        dfs.push(Frame::Enter(child));
                    }
                }
            }
        }

        // Collapse trivial newly inserted OpPhis to fixpoint before emitting.
        let mut phi_changed = true;
        while phi_changed {
            phi_changed = false;
            for phi in &mut fn_phis {
                if phi.dropped {
                    continue;
                }
                let mut unique: Option<u32> = None;
                let mut trivial = true;
                for &(val, _) in &phi.incomings {
                    let r = resolve(&replace, val);
                    if r == phi.phi_id {
                        continue;
                    }
                    match unique {
                        None => unique = Some(r),
                        Some(u) if u == r => {}
                        Some(_) => {
                            trivial = false;
                            break;
                        }
                    }
                }
                if trivial
                    && let Some(target) = unique
                    && target != 0
                {
                    replace[phi.phi_id as usize] = target;
                    phi.dropped = true;
                    phi_changed = true;
                }
            }
        }

        // Drop all promoted live Function OpVariable declarations.
        for (li, &ci) in live_cands.iter().enumerate() {
            if live_active[li] {
                drop_inst[cands[ci].var_k] = true;
                dropped_ids[cands[ci].var_id as usize] = true;
                any_changed = true;
            }
        }

        // Attach surviving OpPhis to each block's OpLabel instruction index.
        let mut phi_slots: Vec<Option<PendingPhi>> = fn_phis.into_iter().map(Some).collect();
        for (bi, pis) in block_phi_indices.into_iter().enumerate() {
            let mut kept_phis = Vec::new();
            for pi in pis {
                if let Some(phi) = phi_slots[pi].take()
                    && !phi.dropped
                {
                    kept_phis.push(phi);
                }
            }
            if !kept_phis.is_empty() {
                label_phis.insert(blocks[bi].start, kept_phis);
            }
        }
    }

    if !any_changed {
        return;
    }

    // Rebuild the module in one pass: drop promoted vars/loads/stores, rewrite value operands,
    // and emit surviving pruned OpPhis immediately after each block's OpLabel.
    let mut out = Vec::with_capacity(words.len());
    out.extend_from_slice(&words[..5]);
    out[3] = next_id;
    let mut out_owners = owners.as_ref().map(|o| Vec::with_capacity(o.len()));
    let mut inside_fn = false;

    for (k, &(at, op, len)) in insts.iter().enumerate() {
        if op == OP_FUNCTION {
            inside_fn = true;
        }
        let drop_meta = matches!(op, OP_NAME | OP_DECORATE | OP_DECORATE_ID)
            && len >= 2
            && (words[at + 1] as usize) < dropped_ids.len()
            && dropped_ids[words[at + 1] as usize];
        let is_end = op == OP_FUNCTION_END;
        if drop_inst[k] || drop_meta {
            if is_end {
                inside_fn = false;
            }
            continue;
        }

        let start_out = out.len();
        out.extend_from_slice(&words[at..at + len]);
        if inside_fn
            && op != OP_FUNCTION
            && !is_end
            && let Some(read) = value_operands(op, len - 1)
        {
            for i in read {
                out[start_out + 1 + i] = resolve(&replace, out[start_out + 1 + i]);
            }
        }
        if let (Some(dst), Some(src)) = (out_owners.as_mut(), owners.as_ref()) {
            dst.push(src[k]);
        }

        if op == OP_LABEL
            && let Some(phis) = label_phis.get(&k)
        {
            for phi in phis {
                let wc = 3 + phi.incomings.len() * 2;
                out.push(((wc as u32) << 16) | OP_PHI);
                out.push(phi.res_ty);
                out.push(phi.phi_id);
                for &(val, pred_lbl) in &phi.incomings {
                    out.push(resolve(&replace, val));
                    out.push(pred_lbl);
                }
                if let (Some(dst), Some(src)) = (out_owners.as_mut(), owners.as_ref()) {
                    dst.push(src[k]);
                }
            }
        }

        if is_end {
            inside_fn = false;
        }
    }

    *words = out;
    if let (Some(dst), Some(src)) = (owners, out_owners) {
        *dst = src;
    }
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

    fn count_fn_vars(words: &[u32]) -> usize {
        instructions(words)
            .into_iter()
            .filter(|&(at, op, len)| op == OP_VARIABLE && len >= 4 && words[at + 3] == SC_FUNCTION)
            .count()
    }

    #[test]
    fn keeps_address_taken_and_uninitialized_function_variables_untouched() {
        let mut b = SpirvBuilder::new(EXEC_MODEL_GL_COMPUTE, "main");
        b.enable_dominator_cse();
        let u32_ty = b.ty_u32();
        let arr_ty = b.ty_array(u32_ty, 2);
        let ptr_u32 = b.ty_ptr(SC_FUNCTION, u32_ty);
        let c0 = b.const_u32(0);
        let entry = b.alloc_id();
        b.enter_entry_block(entry);

        // 1. Address-taken via OpAccessChain
        let arr_var = b.local_var(arr_ty);
        let elem_ptr = b.access_chain(ptr_u32, arr_var, &[c0]);
        b.store(elem_ptr, c0);
        let elem = b.load(u32_ty, elem_ptr);

        // 2. Uninitialized scalar loaded before any store
        let uninit = b.local_var(u32_ty);
        let uninit_val = b.load(u32_ty, uninit);

        let sum = b.emit_res(OP_I_ADD, u32_ty, &[elem, uninit_val]);
        let out_ptr_ty = b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u32_ty);
        let addr = b.const_u64(0x4000);
        let ptr = b.emit_res(OP_CONVERT_U_TO_PTR, out_ptr_ty, &[addr]);
        b.store_aligned(ptr, sum, 4);
        b.ret();

        let words = b.finish(entry);
        assert_eq!(count_fn_vars(&words), 2);
        assert_eq!(count_op(&words, OP_PHI), 0);
    }
}
