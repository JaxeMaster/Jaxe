// SPDX-License-Identifier: GPL-3.0-or-later
//! PLACE, adapted from saka's VIcity (c82eefd77e30c519a9ebb7225db313275085bd66).
//! https://github.com/saka-at/vicity/blob/c82eefd77e30c519a9ebb7225db313275085bd66/crates/vicity-shader/src/emit/bitcode/opt/place.rs
//!
//! Compute identical arithmetic feeding a join once, above the sibling branches.
//! Only sets with a common legal home in the same loop move. Use Jaxe's selected
//! optimizer to merge the copies, then shorten the merged values' live ranges.
//! Calls that observe other lanes pin their operands. Guarded operations, reads,
//! writes, handles and barriers stay put. A program with no eligible sets keeps
//! its original instruction order.

use super::{DEAD, Effect, FOLD, Module, NEW, REUSE, Tree};
use crate::emit::bitcode::{Bin, Cast, Op, Term, V, for_each_operand};

/// Nothing (a block outside every loop, a value not placed).
const NONE: usize = usize::MAX;

/// The loops of a module's reached blocks (natural loops; the module is reducible).
struct Loops {
    /// Per block: the header of the innermost loop it is in.
    inner: Vec<usize>,
    /// Per header: the header of the loop around it.
    parent: Vec<usize>,
    /// Per block: how many loops it is in.
    depth: Vec<u32>,
}

impl Loops {
    /// Whether the loop with header `h` holds block `b`.
    fn holds(&self, h: usize, b: usize) -> bool {
        let mut at = self.inner[b];
        while at != NONE {
            if at == h {
                return true;
            }
            at = self.parent[at];
        }
        false
    }

    /// Whether every loop block `to` is in holds block `from`.
    fn within(&self, to: usize, from: usize) -> bool {
        self.inner[to] == NONE || self.holds(self.inner[to], from)
    }
}

impl Module {
    /// The caller selects the probe or a budgeted lighting trial.
    /// No new optimizer or math flags are enabled by placement.
    pub(crate) fn place_probe_values(&mut self, passes: u32) -> bool {
        self.place_values(passes, false)
    }

    fn place_values(&mut self, passes: u32, siblings: bool) -> bool {
        if passes & (REUSE | DEAD) != (REUSE | DEAD) {
            return false;
        }
        let Some(together) = self.place_merged(siblings) else {
            return false;
        };
        debug_assert!(self.reads_are_made());
        let cleanup = passes & (NEW | FOLD | REUSE | DEAD);
        self.tidy_joins(cleanup);
        if self.place_down(&together) {
            debug_assert!(self.reads_are_made());
            self.tidy_joins(cleanup);
        }
        debug_assert!(self.reads_are_made());
        true
    }

    /// For newly selected programs only, keep a smaller body if its peak
    /// overlapping value ranges also fit the original budget. This is a
    /// static pressure estimate in block order, not a physical VGPR count.
    pub(crate) fn place_lighting_values(&mut self, passes: u32) {
        let mut trial = self.clone();
        if trial.place_values(passes, true) {
            let (before, peak) = self.placement_cost();
            let (after, trial_peak) = trial.placement_cost();
            if after < before && trial_peak <= peak {
                *self = trial;
            }
        }
    }

    fn placement_cost(&self) -> (usize, usize) {
        let mut ranges = vec![(usize::MAX, 0); self.insts.len()];
        let mut pos = 0;
        for block in &self.blocks {
            for &id in block.phis.iter().chain(&block.body) {
                let mut visit = |v| {
                    if let V::Inst(i) = v {
                        let (lo, hi) = &mut ranges[i as usize];
                        *lo = (*lo).min(pos);
                        *hi = (*hi).max(pos);
                    }
                };
                visit(V::Inst(id));
                for_each_operand(&self.insts[id as usize].op, visit);
                pos += 1;
            }
            if let Some(Term::CondBr(V::Inst(i), ..)) = block.term {
                let (lo, hi) = &mut ranges[i as usize];
                *lo = (*lo).min(pos);
                *hi = (*hi).max(pos);
            }
        }
        let mut changes = vec![0i32; pos + 2];
        for (lo, hi) in ranges {
            if lo < hi {
                changes[lo] += 1;
                changes[hi + 1] -= 1;
            }
        }
        let mut live = 0;
        let mut peak = 0;
        for delta in changes {
            live += delta;
            peak = peak.max(live);
        }
        (pos, peak as usize)
    }

    fn loops(&self, tree: &Tree) -> Loops {
        let n = self.blocks.len();
        let mut inner = vec![NONE; n];
        let mut parent = vec![NONE; n];
        let mut seen = vec![usize::MAX; n];
        // Inner headers first: a header is below the headers of the loops around it.
        for &h in tree.order.iter().rev() {
            let latches: Vec<usize> = tree.preds[h]
                .iter()
                .copied()
                .filter(|&p| Self::dominates(&tree.idom, h, p))
                .collect();
            if latches.is_empty() {
                continue;
            }
            let mut stack = latches;
            seen[h] = h;
            if inner[h] == NONE {
                inner[h] = h;
            }
            while let Some(b) = stack.pop() {
                if seen[b] == h {
                    continue;
                }
                seen[b] = h;
                if inner[b] == NONE {
                    inner[b] = h;
                } else {
                    // A block of an inner loop: that loop, or the outermost one known
                    // around it, is in this one.
                    let mut top = inner[b];
                    while parent[top] != NONE {
                        top = parent[top];
                    }
                    if top != h {
                        parent[top] = h;
                    }
                }
                stack.extend(tree.preds[b].iter().copied());
            }
        }
        let mut depth = vec![0u32; n];
        for &b in &tree.order {
            let mut at = inner[b];
            while at != NONE {
                depth[b] += 1;
                at = parent[at];
            }
        }
        Loops {
            inner,
            parent,
            depth,
        }
    }

    /// Whether instruction `i` may be computed anywhere its operands are: see the module
    /// comment.
    fn movable(&self, effects: &[Effect], i: u32) -> bool {
        let inst = &self.insts[i as usize];
        match &inst.op {
            Op::Bin(op, _, count) => match op {
                Bin::UDiv | Bin::URem => false,
                // Signed division, or a float one (`fdiv`, no trap).
                Bin::SDiv => self.int_bits(inst.ty).is_none(),
                Bin::Shl | Bin::LShr | Bin::AShr => matches!(
                    (self.int_bits(inst.ty), self.int_k(*count)),
                    (Some(w), Some((_, k))) if k < u64::from(w)
                ),
                Bin::Add | Bin::Sub | Bin::Mul | Bin::And | Bin::Or | Bin::Xor => true,
            },
            Op::Cmp(..) | Op::Select(..) | Op::Extract(..) => true,
            Op::Cast(c, _) => !matches!(c, Cast::FpToUi | Cast::FpToSi),
            Op::Call(f, args) => {
                effects[*f as usize] == Effect::Pure && self.one_lane_math(*f, args)
            }
            _ => false,
        }
    }

    /// A DXIL math operation of one lane: the unary, binary, tertiary and dot operations
    /// but the derivatives and the division, and the f16 conversions.
    fn one_lane_math(&self, f: u32, args: &[V]) -> bool {
        let Some(name) = self.funcs[f as usize].name.strip_prefix("dx.op.") else {
            return false;
        };
        let family = name.split('.').next().unwrap_or(name);
        let opcode = args.first().and_then(|&v| self.int_k(v)).map(|(_, k)| k);
        matches!(
            family,
            "unary"
                | "binary"
                | "tertiary"
                | "quaternary"
                | "dot2"
                | "dot3"
                | "dot4"
                | "legacyF16ToF32"
                | "legacyF32ToF16"
        ) && matches!(opcode, Some(6..=42 | 44..=56 | 130 | 131))
    }

    /// Whether a call reads its operands in its own lane alone (else they stay where they
    /// are, see the module comment).
    fn reads_own_lane(&self, f: u32, args: &[V]) -> bool {
        let Some(name) = self.funcs[f as usize].name.strip_prefix("dx.op.") else {
            return false;
        };
        self.one_lane_math(f, args)
            || matches!(
                name.split('.').next().unwrap_or(name),
                "bufferLoad"
                    | "bufferStore"
                    | "rawBufferLoad"
                    | "rawBufferStore"
                    | "textureLoad"
                    | "textureStore"
                    | "sampleLevel"
                    | "sampleCmpLevelZero"
                    | "textureGather"
                    | "textureGatherCmp"
                    | "cbufferLoadLegacy"
                    | "createHandleFromHeap"
                    | "createHandleFromBinding"
                    | "annotateHandle"
                    | "atomicBinOp"
                    | "atomicCompareExchange"
                    | "storeOutput"
                    | "bufferUpdateCounter"
                    | "getDimensions"
            )
    }

    /// The block each instruction of a reached block is in.
    fn blocks_of(&self, tree: &Tree) -> Vec<usize> {
        let mut at = vec![NONE; self.insts.len()];
        for &b in &tree.order {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                at[i as usize] = b;
            }
        }
        at
    }

    /// Per instruction, whether it must stay where it is: an operand of an operation that
    /// reads other lanes.
    fn pinned(&self, tree: &Tree) -> Vec<bool> {
        let mut stays = vec![false; self.insts.len()];
        for &b in &tree.order {
            for &i in &self.blocks[b].body {
                if let Op::Call(f, args) = &self.insts[i as usize].op
                    && !self.reads_own_lane(*f, args)
                {
                    for &v in args {
                        if let V::Inst(d) = v {
                            stays[d as usize] = true;
                        }
                    }
                }
            }
        }
        stays
    }

    /// Up: see the module comment. Returns whether an instruction moved.
    fn place_up(&mut self, tree: &Tree, loops: &Loops) -> bool {
        let effects = self.effects();
        let stays = self.pinned(tree);
        let mut at = self.blocks_of(tree);
        let mut moved = false;
        for &b in &tree.order[1..] {
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut kept = Vec::with_capacity(body.len());
            for i in body {
                let mut to = NONE;
                let mut ok = !stays[i as usize] && self.movable(&effects, i);
                if ok {
                    for_each_operand(&self.insts[i as usize].op, |v| {
                        if let V::Inst(d) = v {
                            let db = at[d as usize];
                            if db == NONE {
                                ok = false;
                            } else if to == NONE || tree.depth[db] > tree.depth[to] {
                                to = db;
                            }
                        }
                    });
                }
                if ok && to != NONE && to != b && loops.inner[to] == loops.inner[b] {
                    // After everything there: its operands and what came up before it.
                    self.blocks[to].body.push(i);
                    at[i as usize] = to;
                    moved = true;
                } else {
                    kept.push(i);
                }
            }
            self.blocks[b].body = kept;
        }
        moved
    }

    /// Up, the sets, and every instruction of no set that stays together back where it was:
    /// see the module comment. Returns, per instruction, whether it is in a set that stays
    /// together (none: no set does, and the module is as it was).
    fn place_merged(&mut self, siblings: bool) -> Option<Vec<bool>> {
        if self.blocks.len() < 2 {
            return None;
        }
        let n = self.insts.len();
        let tree = self.dominator_tree();
        let loops = self.loops(&tree);
        let (mut was_in, mut was_at) = (vec![NONE; n], vec![0usize; n]);
        for &b in &tree.order {
            for (k, &i) in self.blocks[b].body.iter().enumerate() {
                (was_in[i as usize], was_at[i as usize]) = (b, k);
            }
        }
        if !self.place_up(&tree, &loops) {
            return None;
        }
        // The sets: the instructions that went up to one block, with one operation of the
        // same operands, each operand read through the first instruction of its own set.
        let key = |m: &Module, i: u32, first: &[u32]| {
            let inst = &m.insts[i as usize];
            let of = |v: V| match v {
                V::Inst(d) => V::Inst(first[d as usize]),
                v => v,
            };
            let (tag, sub, args): (u8, u32, Vec<V>) = match &inst.op {
                Op::Bin(op, a, b) => (0, *op as u32, vec![of(*a), of(*b)]),
                Op::Cast(c, v) => (1, *c as u32, vec![of(*v)]),
                Op::Cmp(p, a, b) => (2, u32::from(*p), vec![of(*a), of(*b)]),
                Op::Select(c, t, f) => (3, 0, vec![of(*c), of(*t), of(*f)]),
                Op::Extract(v, k) => (4, *k, vec![of(*v)]),
                Op::Call(f, args) => (5, *f, args.iter().map(|&a| of(a)).collect()),
                // Not moved (`movable`): a set of its own.
                _ => (6, i, Vec::new()),
            };
            (inst.ty, inst.flags, tag, sub, args)
        };
        let mut first: Vec<u32> = (0..n as u32).collect();
        let mut set_of = vec![usize::MAX; n];
        let mut sets: Vec<Vec<u32>> = Vec::new();
        let mut known = std::collections::HashMap::new();
        for &b in &tree.order {
            for &i in &self.blocks[b].body {
                if was_in[i as usize] == b {
                    continue;
                }
                let s = *known.entry((b, key(self, i, &first))).or_insert_with(|| {
                    sets.push(Vec::new());
                    sets.len() - 1
                });
                first[i as usize] = sets[s].first().copied().unwrap_or(i);
                sets[s].push(i);
                set_of[i as usize] = s;
            }
        }
        // The sets a join takes two or more instructions of, and what they read, transitively.
        let mut wanted = vec![false; sets.len()];
        let mut work = Vec::new();
        for &b in &tree.order {
            for &p in &self.blocks[b].phis {
                let Op::Phi(incoming) = &self.insts[p as usize].op else {
                    continue;
                };
                let mut met: Vec<(usize, u32)> = incoming
                    .iter()
                    .filter_map(|&(v, _)| match v {
                        V::Inst(d) if set_of[d as usize] != usize::MAX => {
                            Some((set_of[d as usize], d))
                        }
                        _ => None,
                    })
                    .collect();
                met.sort_unstable();
                met.dedup();
                for w in met.windows(2) {
                    if w[0].0 == w[1].0 && !wanted[w[0].0] {
                        wanted[w[0].0] = true;
                        work.push(w[0].0);
                    }
                }
            }
        }
        // The extra lighting trial also looks for pure, identical values
        // in separate blocks that are consumed locally rather than by a
        // single phi. Apply the same dominance, loop and operand tests.
        if siblings {
            for (s, set) in sets.iter().enumerate() {
                if !wanted[s] && set.iter().any(|&i| was_in[i as usize] != was_in[set[0] as usize]) {
                    wanted[s] = true;
                    work.push(s);
                }
            }
        }
        while let Some(s) = work.pop() {
            for &j in &sets[s] {
                for_each_operand(&self.insts[j as usize].op, |v| {
                    if let V::Inst(d) = v {
                        let t = set_of[d as usize];
                        if t != usize::MAX && !wanted[t] {
                            wanted[t] = true;
                            work.push(t);
                        }
                    }
                });
            }
        }
        // Where each set that stays together goes: the lowest block of its operands' final
        // places, if that is above each of its instructions' blocks and in the same innermost
        // loop, and its operands each did not go up (and are no join) or are in a set that stays
        // together.
        let mut fin = was_in.clone();
        let mut keep = vec![false; sets.len()];
        let mut done = vec![false; sets.len()];
        for &b in &tree.order {
            for &i in &self.blocks[b].body {
                let s = set_of[i as usize];
                if s == usize::MAX || done[s] {
                    continue;
                }
                // Its operands come before it: their sets are decided.
                done[s] = true;
                if sets[s].len() < 2 || !wanted[s] {
                    continue;
                }
                let mut ok = true;
                for &j in &sets[s] {
                    for_each_operand(&self.insts[j as usize].op, |v| {
                        if let V::Inst(d) = v {
                            let t = set_of[d as usize];
                            ok &= t == usize::MAX || keep[t];
                        }
                    });
                }
                let mut to = NONE;
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(d) = v {
                        let db = fin[d as usize];
                        if db == NONE {
                            ok = false;
                        } else if to == NONE || tree.depth[db] > tree.depth[to] {
                            to = db;
                        }
                    }
                });
                ok &= to != NONE;
                for &j in &sets[s] {
                    let w = was_in[j as usize];
                    ok = ok
                        && Self::dominates(&tree.idom, to, w)
                        && loops.inner[to] == loops.inner[w]
                        // Deep moves keep values live across many unrelated branches.
                        && (!siblings || tree.depth[w] - tree.depth[to] <= 4);
                }
                if ok {
                    keep[s] = true;
                    for &j in &sets[s] {
                        fin[j as usize] = to;
                    }
                }
            }
        }
        let any = keep.contains(&true);
        // Each block: its own instructions in their old order, then those of the sets that come
        // to it, in the order they stand now (operands first).
        let mut mine: Vec<Vec<(usize, u32)>> = vec![Vec::new(); self.blocks.len()];
        let mut come: Vec<Vec<u32>> = vec![Vec::new(); self.blocks.len()];
        for &b in &tree.order {
            for &i in &self.blocks[b].body {
                let (w, f) = (was_in[i as usize], fin[i as usize]);
                if f == w {
                    mine[w].push((was_at[i as usize], i));
                } else {
                    come[f].push(i);
                }
            }
        }
        for &b in &tree.order {
            mine[b].sort_unstable();
            let body = mine[b]
                .iter()
                .map(|&(_, i)| i)
                .chain(come[b].iter().copied())
                .collect();
            self.blocks[b].body = body;
        }
        if !any {
            return None;
        }
        let mut together = vec![false; n];
        for (s, set) in sets.iter().enumerate() {
            for &j in set {
                together[j as usize] = keep[s];
            }
        }
        Some(together)
    }

    /// Down, of the instructions `only` names: see the module comment. Returns whether one
    /// moved.
    fn place_down(&mut self, only: &[bool]) -> bool {
        let n = self.blocks.len();
        let effects = self.effects();
        let tree = self.dominator_tree();
        let loops = self.loops(&tree);
        let stays = self.pinned(&tree);
        let mut at = self.blocks_of(&tree);
        // Per instruction: the instructions that read it, and the blocks that read it at
        // their end (a join's value from that block, a branch's condition).
        let mut readers: Vec<Vec<u32>> = vec![Vec::new(); self.insts.len()];
        let mut ends: Vec<Vec<usize>> = vec![Vec::new(); self.insts.len()];
        for &b in &tree.order {
            for &p in &self.blocks[b].phis {
                if let Op::Phi(incoming) = &self.insts[p as usize].op {
                    for &(v, from) in incoming {
                        if let V::Inst(d) = v {
                            ends[d as usize].push(from);
                        }
                    }
                }
            }
            for &i in &self.blocks[b].body {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(d) = v {
                        readers[d as usize].push(i);
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), ..)) = self.blocks[b].term {
                ends[c as usize].push(b);
            }
        }
        // Per block: what came down to it, the last first.
        let mut front: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut moved = false;
        // Blocks from the bottom, instructions from the end: every reader has its new place
        // before what it reads looks for its own.
        for &b in tree.order.iter().rev() {
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut kept = Vec::with_capacity(body.len());
            for &i in body.iter().rev() {
                let mut low = NONE;
                let mut ok = only.get(i as usize).copied().unwrap_or(false)
                    && !stays[i as usize]
                    && self.movable(&effects, i);
                if ok {
                    let read_in = readers[i as usize].iter().map(|&r| at[r as usize]);
                    for u in ends[i as usize].iter().copied().chain(read_in) {
                        // A use in a block nothing reaches (a join's value from one).
                        if u >= n || tree.idom[u] == NONE {
                            ok = false;
                            break;
                        }
                        low = if low == NONE { u } else { tree.common(low, u) };
                    }
                }
                if !ok || low == NONE || low == b || !Self::dominates(&tree.idom, b, low) {
                    kept.push(i);
                    continue;
                }
                // From there up to the old place: the lowest block in the fewest loops, of
                // those in no loop the old place is not in (the old place is one).
                let (mut best, mut fewest) = (NONE, u32::MAX);
                let mut walk = low;
                while walk != b {
                    if loops.within(walk, b) && loops.depth[walk] < fewest {
                        (best, fewest) = (walk, loops.depth[walk]);
                    }
                    walk = tree.idom[walk];
                }
                if best == NONE || loops.depth[b] < fewest {
                    best = b;
                }
                if best == b {
                    kept.push(i);
                    continue;
                }
                // That block is done: first there, before its readers and before what came
                // down to it before.
                front[best].push(i);
                at[i as usize] = best;
                moved = true;
            }
            kept.reverse();
            self.blocks[b].body = kept;
        }
        for (b, came) in front.into_iter().enumerate() {
            if !came.is_empty() {
                let rest = std::mem::take(&mut self.blocks[b].body);
                self.blocks[b].body = came.into_iter().rev().chain(rest).collect();
            }
        }
        moved
    }
}
