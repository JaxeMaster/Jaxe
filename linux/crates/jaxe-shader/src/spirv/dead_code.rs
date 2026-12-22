//! Removes, from a finished module, function instructions without side effects whose result no
//! other instruction reads. Removing what is never read changes no value the invocation computes
//! or writes.

use std::collections::{HashMap, HashSet};

use super::module::{Owners, UNREAD, instructions, pure, rewrite};
use super::ops::*;

/// GLSL.std.450 instructions that write through a pointer operand.
const GLSL_MODF: u32 = 35;
const GLSL_FREXP: u32 = 51;

pub(super) fn drop_dead_code(words: &mut Vec<u32>, owners: Owners<'_>) {
    let insts = instructions(words);
    let mut sc_of_ptr_ty: HashMap<u32, u32> = HashMap::new();
    let mut ty_of: HashMap<u32, u32> = HashMap::new();
    let mut glsl = None;
    for &(at, op, len) in &insts {
        let a = &words[at + 1..at + len];
        match op {
            OP_TYPE_POINTER => {
                sc_of_ptr_ty.insert(a[0], a[1]);
            }
            OP_EXT_INST_IMPORT if &a[1..] == super::builder::encode_string("GLSL.std.450").as_slice() => glsl = Some(a[0]),
            OP_VARIABLE | OP_ACCESS_CHAIN => {
                ty_of.insert(a[1], a[0]);
            }
            _ => {}
        }
    }
    let class = |ptr: u32| ty_of.get(&ptr).and_then(|t| sc_of_ptr_ty.get(t)).copied();

    let removable = |op: u32, a: &[u32]| -> bool {
        match op {
            OP_LOAD => a.len() == 3 && matches!(class(a[2]), Some(SC_FUNCTION | SC_INPUT | SC_UNIFORM | SC_PUSH_CONSTANT)),
            OP_EXT_INST => Some(a[2]) == glsl && !matches!(a[3], GLSL_MODF | GLSL_FREXP),
            _ => pure(op) & UNREAD != 0,
        }
    };
    let bound = words[3] as usize;
    let mut uses = vec![0u32; bound];
    let mut def = vec![usize::MAX; bound];
    let mut queue = Vec::new();
    // Names and decorations outside functions do not keep results alive.
    let mut inside = false;
    for (k, &(at, op, len)) in insts.iter().enumerate() {
        if op == OP_FUNCTION {
            inside = true;
        }
        if !inside {
            continue;
        }
        let a = &words[at + 1..at + len];
        inside = op != OP_FUNCTION_END;
        let droppable = removable(op, a);
        if droppable {
            def[a[1] as usize] = k;
            queue.push(k);
        }
        // Literals can look like uses, but only values below the bound can name a result.
        for &id in &a[if droppable { 2 } else { 0 }..] {
            if let Some(count) = uses.get_mut(id as usize) {
                *count += 1;
            }
        }
    }
    let mut dead = vec![false; insts.len()];
    let mut removed = HashSet::new();
    while let Some(k) = queue.pop() {
        let (at, _, len) = insts[k];
        let a = &words[at + 1..at + len];
        if dead[k] || uses[a[1] as usize] != 0 {
            continue;
        }
        dead[k] = true;
        removed.insert(a[1]);
        for &id in &a[2..] {
            if let Some(count) = uses.get_mut(id as usize) {
                *count -= 1;
                if *count == 0 && def[id as usize] != usize::MAX {
                    queue.push(def[id as usize]);
                }
            }
        }
    }
    if removed.is_empty() {
        return;
    }
    rewrite(words, owners, &insts, |k, inst| {
        let names_removed =
            matches!(inst[0] & 0xffff, OP_NAME | OP_DECORATE | OP_DECORATE_ID) && removed.contains(&inst[1]);
        if dead[k] || names_removed { 0 } else { inst.len() }
    });
}

#[test]
fn dead_code_removal_keeps_physical_loads_helper_queries_group_ops_and_pointer_writes() {
    use super::builder::SpirvBuilder;

    let mut b = SpirvBuilder::new(EXEC_MODEL_FRAGMENT, "main");
    let label = b.alloc_id();
    let uint = b.ty_u32();
    let int = b.ty_i32();
    let float = b.ty_f32();
    let boolean = b.ty_bool();
    let ptr_ty = b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, uint);
    let address = b.const_u64(0x1000);
    let ptr = b.emit_res(OP_CONVERT_U_TO_PTR, ptr_ty, &[address]);
    b.load_aligned(uint, ptr, 4);
    b.emit_res(OP_IS_HELPER_INVOCATION_EXT, boolean, &[]);
    let scope = b.const_u32(SCOPE_SUBGROUP);
    b.emit_res(OP_GROUP_NON_UNIFORM_ELECT, boolean, &[scope]);
    let x = b.const_f32(1.5);
    let integral = b.local_var(float);
    let exponent = b.local_var(int);
    b.glsl(float, GLSL_MODF, &[x, integral]);
    b.glsl(float, GLSL_FREXP, &[x, exponent]);
    b.glsl(float, GLSL_F_ABS, &[x]);
    let sum = b.emit_res(OP_I_ADD, uint, &[scope, scope]);
    b.name(sum, "unused_sum");
    let prod = b.emit_res(OP_I_MUL, uint, &[sum, sum]);
    b.decorate(prod, DEC_NO_CONTRACTION, &[]);
    b.emit(OP_RETURN, &[]);

    let words = b.finish(label);

    let ops = instructions(&words);
    for op in [OP_LOAD, OP_IS_HELPER_INVOCATION_EXT, OP_GROUP_NON_UNIFORM_ELECT] {
        assert!(ops.iter().any(|&(_, code, _)| code == op), "dropped opcode {op}");
    }
    assert!(!ops.iter().any(|&(_, op, _)| matches!(op, OP_I_ADD | OP_I_MUL)));
    assert!(!ops.iter().any(|&(at, op, _)| op == OP_NAME && words[at + 1] == sum));
    assert!(!ops.iter().any(|&(at, op, _)| op == OP_DECORATE && words[at + 1] == prod));
    let glsl: Vec<_> = ops.iter()
        .filter(|&&(_, op, _)| op == OP_EXT_INST)
        .map(|&(at, _, _)| words[at + 4])
        .collect();
    assert_eq!(glsl, [GLSL_MODF, GLSL_FREXP]);
}
