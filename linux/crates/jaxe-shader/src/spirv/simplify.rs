use super::module::{Owners, UNREAD, instructions, pure, rewrite};
use super::ops::*;
use std::ops::Range;

fn inputs(op: u32, n: usize) -> Option<Range<usize>> {
    Some(match op {
        OP_COMPOSITE_EXTRACT | OP_LOAD => 2..3,
        OP_COMPOSITE_INSERT | OP_VECTOR_SHUFFLE => 2..4,
        OP_EXT_INST => 4..n,
        OP_STORE => 0..2,
        OP_BRANCH_CONDITIONAL | OP_SWITCH | OP_RETURN_VALUE => 0..1,
        OP_FUNCTION_CALL => 3..n,
        OP_VARIABLE => 3..n,
        OP_FUNCTION | OP_FUNCTION_END | OP_LABEL | OP_SELECTION_MERGE | OP_LOOP_MERGE
        | OP_BRANCH => 0..0,
        OP_PHI | OP_COPY_OBJECT => 2..n,
        _ if pure(op) & UNREAD != 0 => 2..n,
        _ => return None,
    })
}

pub(super) fn simplify_module(words: &mut Vec<u32>, mut owners: Owners<'_>) {
    for _ in 0..8 {
        if !simplify_once(words, owners.as_deref_mut()) {
            break;
        }
    }
}

fn simplify_once(words: &mut Vec<u32>, owners: Owners<'_>) -> bool {
    let insts = instructions(words);
    let mut replace = vec![0u32; words[3] as usize];
    let mut branches = Vec::new();
    let mut found = false;
    for (k, &(at, op, len)) in insts.iter().enumerate() {
        let a = &words[at + 1..at + len];
        match op {
            OP_PHI => {
                let mut values = a[2..].iter().step_by(2).copied().filter(|&v| v != a[1]);
                if let Some(v) = values.next()
                    && values.all(|other| v == other)
                {
                    replace[a[1] as usize] = v;
                    found = true;
                }
            }
            OP_COPY_OBJECT => {
                replace[a[1] as usize] = a[2];
                found = true;
            }
            OP_SELECTION_MERGE => {
                if let Some(&(next, OP_BRANCH_CONDITIONAL, n)) = insts.get(k + 1)
                    && n >= 4
                    && words[next + 2] == a[0]
                    && words[next + 3] == a[0]
                {
                    branches.push(k);
                }
            }
            _ => {}
        }
    }
    if !found && branches.is_empty() {
        return false;
    }
    let mut inside = false;
    for &(at, op, len) in &insts {
        let a = &words[at + 1..at + len];
        match op {
            OP_FUNCTION => inside = true,
            OP_FUNCTION_END => inside = false,
            OP_DECORATE | OP_DECORATE_ID => replace[a[0] as usize] = 0,
            _ if inside && inputs(op, a.len()).is_none() => {
                for &word in a {
                    if let Some(slot) = replace.get_mut(word as usize) {
                        *slot = 0;
                    }
                }
            }
            _ => {}
        }
    }
    let mut path = Vec::new();
    for id in 1..replace.len() {
        if replace[id] == 0 {
            continue;
        }
        let mut at = id;
        let target = loop {
            match replace[at] {
                0 => break at as u32,
                u32::MAX => break 0,
                next => {
                    path.push(at);
                    replace[at] = u32::MAX;
                    at = next as usize;
                }
            }
        };
        for i in path.drain(..) {
            replace[i] = target;
        }
    }
    if branches.is_empty() && replace.iter().all(|&v| v == 0) {
        return false;
    }
    let mut branches = branches.into_iter().peekable();
    rewrite(words, owners, &insts, |k, inst| {
        let op = inst[0] & 0xffff;
        if (matches!(op, OP_PHI | OP_COPY_OBJECT) && replace[inst[2] as usize] != 0)
            || (op == OP_NAME && replace[inst[1] as usize] != 0)
            || branches.peek() == Some(&k)
        {
            return 0;
        }
        if branches.next_if(|&merge| merge + 1 == k).is_some() {
            inst[0] = (2 << 16) | OP_BRANCH;
            inst[1] = inst[2];
            return 2;
        }
        if let Some(range) = inputs(op, inst.len() - 1) {
            for word in &mut inst[1..][range] {
                let id = replace[*word as usize];
                if id != 0 {
                    *word = id;
                }
            }
        }
        inst.len()
    });
    true
}
