//! Where a mesh program's own vertex and primitive counts are made ([`super::mesh_fold`]).
//! Ported from bandaid (`emit/meshexact.rs`, GPL-3.0-or-later).
//!
//! The console program sends its counts from thread 0 in one allocation request
//! (`s_sendmsg` 9, `m0 = vertices | primitives << 12`), inside a branch only thread 0 takes;
//! DXIL wants one `setMeshOutputCounts` that dominates every output write, with the same values
//! in every thread. The two values are made in or above the block before that branch, which
//! every thread runs: the call goes at that block's exit, without a barrier.

use std::collections::{HashMap, HashSet};

use crate::gfx10::{Fields, Operand};
use crate::ir::{Inst, M0, Program, Reg, Value};

#[derive(Debug, Clone, Copy)]
pub(super) struct Plan {
    /// The request block's immediate dominator: the counts go at its exit.
    pub block: usize,
    pub vertices: Value,
    pub primitives: Value,
}

/// The plan of mesh program `p`, whose one allocation request is in block `a` with immediate
/// dominator `d`. None where the request or the exports are not of the compiler's usual form.
pub(super) fn plan(p: &Program, a: usize, d: usize, alloc_req: u16) -> Option<Plan> {
    let mut def: HashMap<Value, (usize, usize)> = HashMap::new();
    for (b, blk) in p.blocks.iter().enumerate() {
        for (i, inst) in blk.insts.iter().enumerate() {
            for &(_, w) in &inst.writes {
                def.insert(w, (b, i));
            }
        }
    }
    let made_by = |v: Value| def.get(&v).map(|&(b, i)| &p.blocks[b].insts[i]);
    let scalar = |inst: &Inst, k: usize| -> Option<Value> {
        let Fields::Sop { src, .. } = &inst.fields else {
            return None;
        };
        match src.get(k)? {
            &Operand::Scalar { code, dwords: 1 } => inst.read(Reg::S(code)),
            _ => None,
        }
    };
    // a value through its plain copies
    let moves = |mut v: Value| {
        for _ in 0..64 {
            match made_by(v).filter(|i| i.name() == "s_mov_b32").and_then(|i| scalar(i, 0)) {
                Some(w) => v = w,
                None => break,
            }
        }
        v
    };
    let request = p.blocks[a].insts.iter().find(|i| {
        i.name() == "s_sendmsg" && matches!(i.fields, Fields::Sopp { imm } if imm & 0xF == alloc_req)
    })?;
    let or = made_by(moves(request.read(Reg::S(M0))?)).filter(|i| i.name() == "s_or_b32")?;
    let sides = [moves(scalar(or, 0)?), moves(scalar(or, 1)?)];
    let shifted = |v: Value| {
        let inst = made_by(v).filter(|i| i.name() == "s_lshl_b32")?;
        let Fields::Sop { src, .. } = &inst.fields else {
            return None;
        };
        // inline constant 140: 12
        matches!(src.get(1), Some(Operand::Const(140) | Operand::Literal(12)))
            .then(|| scalar(inst, 0))
            .flatten()
            .map(moves)
    };
    let (vertices, primitives) = match (shifted(sides[0]), shifted(sides[1])) {
        (None, Some(p)) => (sides[0], p),
        (Some(p), None) => (sides[1], p),
        _ => return None,
    };
    // Both made above the request's own block, not by its joins.
    let joins: HashSet<Value> = p.blocks[a].phis.iter().map(|phi| phi.value).collect();
    if [vertices, primitives]
        .iter()
        .any(|v| def.get(v).is_some_and(|at| at.0 == a) || joins.contains(v))
    {
        return None;
    }
    // Every export is behind the block, none in it.
    let mut before = vec![false; p.blocks.len()];
    let mut stack = vec![0usize];
    while let Some(b) = stack.pop() {
        if b != d && !std::mem::replace(&mut before[b], true) {
            stack.extend(p.blocks[b].exit.successors());
        }
    }
    before[d] = true;
    let exports = |b: usize| {
        p.blocks[b]
            .insts
            .iter()
            .any(|i| matches!(i.fields, Fields::Exp { .. }))
    };
    if (0..p.blocks.len()).any(|b| before[b] && exports(b)) {
        return None;
    }
    Some(Plan {
        block: d,
        vertices,
        primitives,
    })
}
