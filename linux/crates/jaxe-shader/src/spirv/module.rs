use std::collections::HashMap;

use super::ops::*;

pub(super) type Owners<'a> = Option<&'a mut Vec<super::op_tally::Key>>;
pub(super) type Inst = (usize, u32, usize);

pub(super) const ANYWHERE: u8 = 1;
pub(super) const IN_BLOCK: u8 = 2;
pub(super) const DOMINATED: u8 = 4;
pub(super) const UNREAD: u8 = 8;

pub(super) const fn pure(op: u32) -> u8 {
    match op {
        OP_ACCESS_CHAIN | OP_COMPOSITE_CONSTRUCT | OP_COMPOSITE_EXTRACT | OP_VECTOR_EXTRACT_DYNAMIC | OP_SELECT
        | OP_BITCAST | OP_U_CONVERT | OP_S_CONVERT | OP_I_ADD | OP_I_SUB | OP_I_MUL | OP_S_NEGATE | OP_NOT
        | OP_SHIFT_RIGHT_LOGICAL | OP_SHIFT_RIGHT_ARITHMETIC | OP_SHIFT_LEFT_LOGICAL | OP_BITWISE_OR
        | OP_BITWISE_XOR | OP_BITWISE_AND | OP_BITFIELD_INSERT | OP_BITFIELD_S_EXTRACT | OP_BITFIELD_U_EXTRACT
        | OP_BIT_COUNT | OP_I_EQUAL..=OP_S_LESS_THAN_EQUAL | OP_LOGICAL_EQUAL | OP_LOGICAL_NOT_EQUAL
        | OP_LOGICAL_OR | OP_LOGICAL_AND | OP_LOGICAL_NOT => ANYWHERE | IN_BLOCK | DOMINATED | UNREAD,
        OP_F_ADD | OP_F_SUB | OP_F_MUL | OP_F_NEGATE | OP_F_CONVERT | OP_CONVERT_S_TO_F | OP_CONVERT_U_TO_F
        | OP_IS_NAN | OP_IS_INF | OP_F_ORD_EQUAL..=OP_F_UNORD_GREATER_THAN_EQUAL => IN_BLOCK | DOMINATED | UNREAD,
        OP_F_DIV => DOMINATED | UNREAD,
        OP_COMPOSITE_INSERT | OP_VECTOR_SHUFFLE | OP_I_ADD_CARRY | OP_I_SUB_BORROW | OP_U_MUL_EXTENDED
        | OP_S_MUL_EXTENDED | OP_BIT_REVERSE => DOMINATED,
        OP_COPY_OBJECT | OP_PHI | OP_CONVERT_F_TO_U | OP_CONVERT_F_TO_S | OP_CONVERT_U_TO_PTR => UNREAD,
        _ => 0,
    }
}

pub(super) fn instructions(words: &[u32]) -> Vec<Inst> {
    let mut out = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let len = (words[at] >> 16) as usize;
        out.push((at, words[at] & 0xffff, len));
        at += len;
    }
    out
}

pub(super) fn functions(insts: &[Inst]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut begin = None;
    for (k, &(_, op, _)) in insts.iter().enumerate() {
        match op {
            OP_FUNCTION => begin = Some(k),
            OP_FUNCTION_END => out.extend(begin.take().map(|begin| (begin, k))),
            _ => {}
        }
    }
    out
}

pub(super) fn rewrite(
    words: &mut Vec<u32>,
    mut owners: Owners<'_>,
    insts: &[Inst],
    mut keep: impl FnMut(usize, &mut [u32]) -> usize,
) {
    let (mut write, mut kept) = (5, 0);
    for (k, &(at, _, len)) in insts.iter().enumerate() {
        let n = keep(k, &mut words[at..at + len]);
        if n == 0 {
            continue;
        }
        words.copy_within(at..at + n, write);
        write += n;
        if let Some(keys) = owners.as_deref_mut() {
            keys[kept] = keys[k];
        }
        kept += 1;
    }
    words.truncate(write);
    if let Some(keys) = owners {
        keys.truncate(kept);
    }
}

pub(super) fn value_operands(op: u32, n: usize) -> Option<impl Iterator<Item = usize>> {
    let (head, tail, step) = match op {
        OP_FUNCTION | OP_FUNCTION_PARAMETER | OP_FUNCTION_END | OP_LABEL | OP_SELECTION_MERGE | OP_LOOP_MERGE
        | OP_BRANCH | OP_RETURN | OP_UNREACHABLE | OP_EMIT_VERTEX | OP_END_PRIMITIVE
        | OP_DEMOTE_TO_HELPER_INVOCATION | OP_IS_HELPER_INVOCATION_EXT | OP_GROUP_NON_UNIFORM_ELECT
        | OP_READ_CLOCK_KHR => (0..0, n, 1),
        OP_RETURN_VALUE | OP_BRANCH_CONDITIONAL | OP_SWITCH | OP_RAY_QUERY_TERMINATE_KHR
        | OP_RAY_QUERY_CONFIRM_INTERSECTION_KHR => (0..1, n, 1),
        OP_STORE | OP_MEMORY_BARRIER | OP_SET_MESH_OUTPUTS_EXT => (0..2, n, 1),
        OP_CONTROL_BARRIER => (0..3, n, 1),
        OP_EMIT_MESH_TASKS_EXT | OP_RAY_QUERY_INITIALIZE_KHR => (0..0, 0, 1),
        OP_VARIABLE | OP_FUNCTION_CALL => (0..0, 3, 1),
        OP_LOAD | OP_COMPOSITE_EXTRACT => (2..3, n, 1),
        OP_COMPOSITE_INSERT | OP_VECTOR_SHUFFLE => (2..4, n, 1),
        OP_EXT_INST => (0..0, 4, 1),
        OP_PHI => (0..0, 2, 2),
        OP_GROUP_NON_UNIFORM_BALLOT_BIT_COUNT | OP_GROUP_NON_UNIFORM_I_ADD | OP_GROUP_NON_UNIFORM_S_MIN
        | OP_GROUP_NON_UNIFORM_U_MIN | OP_GROUP_NON_UNIFORM_S_MAX | OP_GROUP_NON_UNIFORM_U_MAX
        | OP_GROUP_NON_UNIFORM_BITWISE_AND | OP_GROUP_NON_UNIFORM_BITWISE_OR
        | OP_GROUP_NON_UNIFORM_BITWISE_XOR => (2..3, 4, 1),
        OP_IMAGE_SAMPLE_IMPLICIT_LOD | OP_IMAGE_SAMPLE_EXPLICIT_LOD | OP_IMAGE_FETCH | OP_IMAGE_READ => (2..4, 5, 1),
        OP_IMAGE_SAMPLE_DREF_IMPLICIT_LOD | OP_IMAGE_SAMPLE_DREF_EXPLICIT_LOD | OP_IMAGE_GATHER
        | OP_IMAGE_DREF_GATHER => (2..5, 6, 1),
        OP_IMAGE_WRITE => (0..3, 4, 1),
        OP_ACCESS_CHAIN | OP_COMPOSITE_CONSTRUCT | OP_VECTOR_EXTRACT_DYNAMIC | OP_COPY_OBJECT | OP_SAMPLED_IMAGE
        | OP_IMAGE_TEXEL_POINTER | OP_IMAGE_QUERY_SIZE_LOD | OP_IMAGE_QUERY_SIZE | OP_IMAGE_QUERY_LOD
        | OP_IMAGE_QUERY_LEVELS | OP_IMAGE_QUERY_SAMPLES | OP_CONVERT_F_TO_U | OP_CONVERT_F_TO_S
        | OP_CONVERT_S_TO_F | OP_CONVERT_U_TO_F | OP_U_CONVERT | OP_S_CONVERT | OP_F_CONVERT
        | OP_CONVERT_U_TO_PTR | OP_CONVERT_U_TO_ACCELERATION_STRUCTURE_KHR | OP_BITCAST | OP_S_NEGATE
        | OP_F_NEGATE | OP_I_ADD | OP_F_ADD | OP_I_SUB | OP_F_SUB | OP_I_MUL | OP_F_MUL | OP_U_DIV | OP_F_DIV
        | OP_U_MOD | OP_I_ADD_CARRY | OP_I_SUB_BORROW | OP_U_MUL_EXTENDED | OP_S_MUL_EXTENDED | OP_IS_NAN
        | OP_IS_INF | OP_LOGICAL_EQUAL | OP_LOGICAL_NOT_EQUAL | OP_LOGICAL_OR | OP_LOGICAL_AND | OP_LOGICAL_NOT
        | OP_SELECT | OP_I_EQUAL..=OP_F_UNORD_GREATER_THAN_EQUAL | OP_SHIFT_RIGHT_LOGICAL
        | OP_SHIFT_RIGHT_ARITHMETIC | OP_SHIFT_LEFT_LOGICAL | OP_BITWISE_OR | OP_BITWISE_XOR | OP_BITWISE_AND
        | OP_NOT | OP_BITFIELD_INSERT | OP_BITFIELD_S_EXTRACT | OP_BITFIELD_U_EXTRACT | OP_BIT_REVERSE
        | OP_BIT_COUNT | OP_ATOMIC_EXCHANGE | OP_ATOMIC_COMPARE_EXCHANGE | OP_ATOMIC_I_ADD | OP_ATOMIC_I_SUB
        | OP_ATOMIC_S_MIN | OP_ATOMIC_U_MIN | OP_ATOMIC_S_MAX | OP_ATOMIC_U_MAX | OP_ATOMIC_AND | OP_ATOMIC_OR
        | OP_ATOMIC_XOR | OP_GROUP_NON_UNIFORM_ANY | OP_GROUP_NON_UNIFORM_BROADCAST
        | OP_GROUP_NON_UNIFORM_BROADCAST_FIRST | OP_GROUP_NON_UNIFORM_BALLOT | OP_GROUP_NON_UNIFORM_INVERSE_BALLOT
        | OP_GROUP_NON_UNIFORM_BALLOT_FIND_LSB | OP_GROUP_NON_UNIFORM_BALLOT_FIND_MSB
        | OP_GROUP_NON_UNIFORM_SHUFFLE | OP_GROUP_NON_UNIFORM_SHUFFLE_XOR | OP_GROUP_NON_UNIFORM_QUAD_BROADCAST
        | OP_GROUP_NON_UNIFORM_QUAD_SWAP | OP_RAY_QUERY_PROCEED_KHR | OP_RAY_QUERY_GET_INTERSECTION_TYPE_KHR
        | OP_RAY_QUERY_GET_INTERSECTION_T_KHR | OP_RAY_QUERY_GET_INTERSECTION_INSTANCE_CUSTOM_INDEX_KHR
        | OP_RAY_QUERY_GET_INTERSECTION_INSTANCE_ID_KHR
        | OP_RAY_QUERY_GET_INTERSECTION_INSTANCE_SBT_OFFSET_KHR
        | OP_RAY_QUERY_GET_INTERSECTION_GEOMETRY_INDEX_KHR | OP_RAY_QUERY_GET_INTERSECTION_PRIMITIVE_INDEX_KHR
        | OP_RAY_QUERY_GET_INTERSECTION_BARYCENTRICS_KHR | OP_RAY_QUERY_GET_INTERSECTION_FRONT_FACE_KHR
        | OP_RAY_QUERY_GET_INTERSECTION_TRIANGLE_VERTEX_POSITIONS_KHR
        | OP_RAY_QUERY_GET_INTERSECTION_OBJECT_TO_WORLD_KHR => (0..0, 2, 1),
        _ => return None,
    };
    Some((head.start..head.end.min(n)).chain((tail..n).step_by(step)))
}

pub(super) fn values(op: u32, a: &[u32]) -> impl Iterator<Item = u32> + '_ {
    let known = value_operands(op, a.len());
    let every = if known.is_some() { 0..0 } else { 0..a.len() };
    known.into_iter().flatten().chain(every).map(move |i| a[i])
}

pub(super) fn opaque_ids(words: &[u32], insts: &[Inst], functions: &[(usize, usize)], opaque: &mut [bool]) {
    for &(begin, end) in functions {
        for &(at, op, len) in &insts[begin + 1..end] {
            if value_operands(op, len - 1).is_some() {
                continue;
            }
            for &word in &words[at + 1..at + len] {
                if let Some(slot) = opaque.get_mut(word as usize) {
                    *slot = true;
                }
            }
        }
    }
}

pub(super) fn resolve(replace: &[u32], mut id: u32) -> u32 {
    while let Some(&next) = replace.get(id as usize)
        && next != 0
    {
        id = next;
    }
    id
}

pub(super) struct Block {
    pub(super) label: u32,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) succs: Vec<usize>,
    pub(super) preds: Vec<usize>,
}

pub(super) fn blocks_of(words: &[u32], insts: &[Inst], begin: usize, end: usize) -> Vec<Block> {
    let starts: Vec<usize> = (begin + 1..end).filter(|&k| insts[k].1 == OP_LABEL).collect();
    let mut index = HashMap::new();
    let mut blocks = Vec::with_capacity(starts.len());
    for (b, &start) in starts.iter().enumerate() {
        let label = words[insts[start].0 + 1];
        index.insert(label, b);
        let end = starts.get(b + 1).copied().unwrap_or(end);
        blocks.push(Block { label, start, end, succs: Vec::new(), preds: Vec::new() });
    }
    for b in 0..blocks.len() {
        let (at, op, len) = insts[blocks[b].end - 1];
        let a = &words[at + 1..at + len];
        let (head, tail) = match op {
            OP_BRANCH => (0..a.len().min(1), a.len()),
            OP_BRANCH_CONDITIONAL if a.len() >= 3 => (1..3, a.len()),
            OP_SWITCH if a.len() >= 2 => (1..2, 3),
            _ => (0..0, a.len()),
        };
        for i in head.chain((tail..a.len()).step_by(2)) {
            if let Some(&s) = index.get(&a[i])
                && !blocks[b].succs.contains(&s)
            {
                blocks[b].succs.push(s);
                blocks[s].preds.push(b);
            }
        }
    }
    blocks
}

pub(super) struct Flow {
    pub(super) blocks: Vec<Block>,
    pub(super) rpo: Vec<usize>,
    pub(super) reachable: Vec<bool>,
    pub(super) children: Vec<Vec<usize>>,
    preds: Vec<Vec<usize>>,
    idom: Vec<usize>,
}

impl Flow {
    pub(super) fn new(blocks: Vec<Block>) -> Self {
        let n = blocks.len();
        let mut reachable = vec![false; n];
        let mut postorder = Vec::with_capacity(n);
        let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
        reachable[0] = true;
        while let Some((b, next_idx)) = stack.last_mut() {
            let b = *b;
            if *next_idx < blocks[b].succs.len() {
                let succ = blocks[b].succs[*next_idx];
                *next_idx += 1;
                if !reachable[succ] {
                    reachable[succ] = true;
                    stack.push((succ, 0));
                }
            } else {
                postorder.push(b);
                stack.pop();
            }
        }
        postorder.reverse();
        let rpo = postorder;
        let mut rpo_num = vec![usize::MAX; n];
        for (idx, &b) in rpo.iter().enumerate() {
            rpo_num[b] = idx;
        }
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); rpo.len()];
        for (u_rpo, &u) in rpo.iter().enumerate() {
            for &v in &blocks[u].succs {
                let v_rpo = rpo_num[v];
                if v_rpo != usize::MAX {
                    preds[v_rpo].push(u_rpo);
                }
            }
        }
        let mut idom = vec![usize::MAX; rpo.len()];
        idom[0] = 0;
        let intersect = |mut b1: usize, mut b2: usize, idom: &[usize]| -> usize {
            while b1 != b2 {
                while b1 > b2 {
                    b1 = idom[b1];
                }
                while b2 > b1 {
                    b2 = idom[b2];
                }
            }
            b1
        };
        let mut changed = true;
        while changed {
            changed = false;
            for b in 1..rpo.len() {
                let mut new_idom = usize::MAX;
                for &p in &preds[b] {
                    if idom[p] != usize::MAX {
                        new_idom = if new_idom == usize::MAX { p } else { intersect(p, new_idom, &idom) };
                    }
                }
                if new_idom != usize::MAX && idom[b] != new_idom {
                    idom[b] = new_idom;
                    changed = true;
                }
            }
        }
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
        for b_rpo in 1..rpo.len() {
            let p_rpo = idom[b_rpo];
            if p_rpo != usize::MAX {
                children[rpo[p_rpo]].push(rpo[b_rpo]);
            }
        }
        Self { blocks, rpo, reachable, children, preds, idom }
    }

    pub(super) fn frontiers(&self) -> Vec<Vec<usize>> {
        let mut df: Vec<Vec<usize>> = vec![Vec::new(); self.blocks.len()];
        for (b_rpo, preds) in self.preds.iter().enumerate() {
            if preds.len() < 2 {
                continue;
            }
            let b = self.rpo[b_rpo];
            let stop = self.idom[b_rpo];
            for &p_rpo in preds {
                let mut runner = p_rpo;
                while runner != stop && runner != usize::MAX {
                    let r_blk = self.rpo[runner];
                    if !df[r_blk].contains(&b) {
                        df[r_blk].push(b);
                    }
                    runner = self.idom[runner];
                }
            }
        }
        df
    }
}
