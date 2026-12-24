//! A mesh group of 64, 96 or 128 threads run as one wave of 32 lanes that loops over the
//! console's waves ([`super::super::super::mesh_fold`]).
//! Ported from bandaid (`emit/bitcode/mesh_fold.rs`, `emit/bitcode/opt/mesh_fold_v2.rs`,
//! GPL-3.0-or-later).
//!
//! A host of 32-lane waves runs such a group as two to four waves, and each of them makes for
//! itself what is the same for the whole group: the meshlet's and the instance's records, their
//! views and matrices. Here that is made once, ahead of the loop; iteration k is the console's
//! wave k (thread = lane + 32 k), and the loop ends after the wave that holds the last vertex
//! or primitive of the program's own counts.

use std::collections::{HashMap, HashSet};

use super::{Effect, Module, effect};
use crate::emit::bitcode::{Attr, Bin, Op, Term, Ty, TypeDef, V, for_each_operand, map_operands, pred, successors};

const COUNTS: i64 = 168;
const INDICES: i64 = 169;

/// 32-bit values kept over the loop at most: they hold registers all through it.
const MOST_KEPT: usize = 24;

/// The loop [`Module::fold_waves`] made.
struct Fold {
    preheader: usize,
    header: usize,
    latch: usize,
}

impl Module {
    fn call_name(&self, i: u32) -> &str {
        match &self.insts[i as usize].op {
            Op::Call(f, _) => {
                let name = self.funcs[*f as usize].name.as_str();
                name.strip_prefix("dx.op.").unwrap_or(name)
            }
            _ => "",
        }
    }

    fn reads_any(&self, i: u32, of: impl Fn(u32) -> bool) -> bool {
        let mut any = false;
        for_each_operand(&self.insts[i as usize].op, |v| {
            any |= matches!(v, V::Inst(d) if of(d));
        });
        any
    }

    /// [`Self::fold_waves`], then the reads every iteration makes alike moved ahead of the loop.
    pub(crate) fn fold_mesh_waves(&mut self, waves: u32, i32t: Ty, passes: u32) -> bool {
        let Some(fold) = self.fold_waves(waves, i32t) else {
            return false;
        };
        self.raise_shared_reads(&fold);
        self.tidy_joins(passes);
        true
    }

    /// Runs the `32 * waves` threads of this mesh program (2 to 4 waves) in one wave of 32
    /// lanes. The program must have one block every thread passes ahead of its first branch on
    /// the thread's index, counts that do not follow from that index, and lanes that look at each
    /// other through `waveReadLaneFirst` and `quadReadLaneAt` alone (an iteration has the lanes
    /// of one console wave); it writes nothing but its outputs, at the thread's own index.
    /// None, with nothing changed, for any other program.
    fn fold_waves(&mut self, waves: u32, i32t: Ty) -> Option<Fold> {
        if !(2..=4).contains(&waves)
            || self.blocks.is_empty()
            || self.globals.iter().any(|g| g.init.is_none())
            || !self.blocks[0].phis.is_empty()
        {
            return None;
        }
        let old = self.blocks.len();
        let reached = self.reached();
        let blocks: Vec<usize> = (0..old).filter(|&b| reached[b]).collect();
        if blocks.iter().any(|&b| successors(self.blocks[b].term).contains(&0)) {
            return None;
        }

        // What the program does, and where its thread index is read.
        let mut counts = None;
        let (mut threads, mut writes) = (HashSet::new(), HashSet::new());
        let mut places = Vec::new();
        let mut owner = vec![usize::MAX; self.insts.len()];
        for &b in &blocks {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                owner[i as usize] = b;
                let args = match &self.insts[i as usize].op {
                    Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => return None,
                    Op::Call(_, args) => args,
                    _ => continue,
                };
                let code = args.first().and_then(|&a| self.int_value(a))?;
                let name = self.call_name(i);
                match code {
                    COUNTS if counts.is_some() => return None,
                    COUNTS => counts = Some((b, i, args[1], args[2])),
                    INDICES => {
                        writes.insert(i);
                        places.push(args[1]);
                    }
                    96 => {
                        threads.insert(i);
                    }
                    // reads of other lanes: iteration k has the lanes of console wave k
                    118 | 122 => {}
                    // thread ids of another form
                    93 | 95 => return None,
                    _ if name.starts_with("storeVertexOutput") || name.starts_with("storePrimitiveOutput") => {
                        writes.insert(i);
                        places.push(*args.get(5)?);
                    }
                    _ if name.starts_with("wave") || name.starts_with("quad") => return None,
                    _ if effect(&self.funcs[self.callee(i)?]) == Effect::Writes => return None,
                    _ => {}
                }
            }
        }
        let (counts_at, counts_call, vertices, primitives) = counts?;
        if threads.is_empty()
            || places.is_empty()
            || !places.iter().all(|v| matches!(v, V::Inst(i) if threads.contains(i)))
        {
            return None;
        }

        // The values that follow from the thread index.
        let mut own = vec![false; self.insts.len()];
        threads.iter().for_each(|&t| own[t as usize] = true);
        loop {
            let mut changed = false;
            for &b in &blocks {
                for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                    if !own[i as usize] && self.reads_any(i, |d| own[d as usize]) {
                        own[i as usize] = true;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }

        // The blocks ahead of the first branch on it (or the first write): one way in, at the
        // entry, and one block out, `cut`.
        let (mut ahead, mut cuts) = (HashSet::new(), HashSet::new());
        let (mut seen, mut work) = (HashSet::new(), vec![0usize]);
        while let Some(b) = work.pop() {
            if !seen.insert(b) {
                continue;
            }
            let ends = b == counts_at || self.blocks[b].body.iter().any(|i| writes.contains(i));
            match self.blocks[b].term {
                Some(Term::Br(t)) if !ends => {
                    ahead.insert(b);
                    work.push(t);
                }
                Some(Term::CondBr(c, t, f)) if !ends && !matches!(c, V::Inst(i) if own[i as usize]) => {
                    ahead.insert(b);
                    work.extend([t, f]);
                }
                _ => {
                    cuts.insert(b);
                }
            }
        }
        if cuts.len() != 1 {
            return None;
        }
        let cut = *cuts.iter().next()?;
        let tree = self.dominator_tree();
        let inside = |b: usize| b == cut || ahead.contains(&b);
        for &b in &blocks {
            // no way back into them
            let back = |s: &usize| {
                inside(*s) && (!inside(b) || b == cut || Self::dominates(&tree.idom, *s, b))
            };
            if successors(self.blocks[b].term).iter().any(back) {
                return None;
            }
            // and in them nothing of the thread's but in the first and the last
            let held = &self.blocks[b];
            if ahead.contains(&b) && b != 0 && held.phis.iter().chain(&held.body).any(|&i| own[i as usize]) {
                return None;
            }
        }
        if self.blocks[cut].phis.iter().any(|&i| own[i as usize])
            || !Self::dominates(&tree.idom, cut, counts_at)
        {
            return None;
        }
        // Every way from `cut` to an end passes the counts.
        let (mut seen, mut work) = (vec![false; old], vec![cut]);
        while let Some(b) = work.pop() {
            if b == counts_at || std::mem::replace(&mut seen[b], true) {
                continue;
            }
            let next = successors(self.blocks[b].term);
            if next.is_empty() {
                return None;
            }
            work.extend(next.iter().copied());
        }

        // What the counts are made of: the same in every lane, so a first-lane read of it is
        // its value. It stands in blocks that dominate the counts, which every thread runs once,
        // and the program writes no memory: all but a join can stand in `cut` as well.
        let mut needed = HashSet::new();
        let mut work = vec![vertices, primitives];
        while let Some(v) = work.pop() {
            let V::Inst(i) = v else { continue };
            if !needed.insert(i) {
                continue;
            }
            if own[i as usize]
                || !inside(owner[i as usize]) && matches!(self.insts[i as usize].op, Op::Phi(_))
            {
                return None;
            }
            for_each_operand(&self.insts[i as usize].op, |v| work.push(v));
        }
        // in the order the blocks run them
        let raised: Vec<u32> = tree
            .order
            .iter()
            .filter(|&&b| !inside(b))
            .flat_map(|&b| &self.blocks[b].body)
            .copied()
            .filter(|i| needed.contains(i))
            .collect();

        // From here on the module changes. What follows from the thread index moves into the loop.
        let mut moved = Vec::new();
        let mut in_loop = vec![false; self.insts.len()];
        for b in if cut == 0 { vec![0] } else { vec![0, cut] } {
            let mut kept = Vec::new();
            for i in std::mem::take(&mut self.blocks[b].body) {
                if i == counts_call || threads.contains(&i) {
                    continue;
                }
                if own[i as usize]
                    || writes.contains(&i)
                    || self.reads_any(i, |d| in_loop[d as usize])
                {
                    in_loop[i as usize] = true;
                    moved.push(i);
                } else {
                    kept.push(i);
                }
            }
            self.blocks[b].body = kept;
        }
        for &b in blocks.iter().filter(|&&b| !inside(b)) {
            self.blocks[b]
                .body
                .retain(|i| *i != counts_call && !needed.contains(i) && !threads.contains(i));
        }
        self.blocks[cut].body.extend(raised);
        self.blocks[cut].body.push(counts_call);

        let [body, header, latch, exit, preheader] = std::array::from_fn(|_| self.new_block());
        let out = self.blocks[cut].term.take();
        for &b in blocks.iter().filter(|&&b| !inside(b)) {
            for p in self.blocks[b].phis.clone() {
                if let Op::Phi(from) = &mut self.insts[p as usize].op {
                    from.iter_mut().filter(|x| x.1 == cut).for_each(|x| x.1 = body);
                }
            }
        }
        self.blocks[body].body = moved;
        self.blocks[body].term = out;

        // trips = ceil(min(max(vertices, primitives), threads) / 32); none for an empty meshlet
        let fty = self.func_ty(i32t, vec![i32t]);
        self.ptr(fty);
        let id = self.function("dx.op.flattenedThreadIdInGroup.i32", fty, Some(Attr::ReadNone), false);
        let code = self.i32(96);
        let lane = self.call(cut, id, vec![code]);
        let [zero, one, five, round, most] = [0, 1, 5, 31, waves * 32].map(|k| self.i32(k));
        let more = self.cmp(cut, pred::IUGT, vertices, primitives);
        let n = self.select(cut, more, vertices, primitives);
        let fits = self.cmp(cut, pred::IULT, n, most);
        let n = self.select(cut, fits, n, most);
        let n = self.bin(cut, Bin::Add, n, round);
        let trips = self.bin(cut, Bin::LShr, n, five);
        let some = self.cmp(cut, pred::NE, trips, zero);
        self.terminate(cut, Term::CondBr(some, preheader, exit));
        self.terminate(preheader, Term::Br(header));
        let wave = self.phi(header, i32t);
        let base = self.bin(header, Bin::Shl, wave, five);
        let thread = self.bin(header, Bin::Add, lane, base);
        self.terminate(header, Term::Br(body));
        let next = self.bin(latch, Bin::Add, wave, one);
        let on = self.cmp(latch, pred::IULT, next, trips);
        self.terminate(latch, Term::CondBr(on, header, exit));
        self.terminate(exit, Term::Ret);
        self.set_phi(wave, vec![(zero, preheader), (next, latch)]);

        for b in 0..old {
            if !reached[b] {
                self.blocks[b] = Default::default();
                self.blocks[b].term = Some(Term::Ret);
            }
        }
        let looped: Vec<usize> = blocks.iter().copied().filter(|&b| !inside(b)).chain([body]).collect();
        for b in looped {
            // (a branch cannot be on the index itself: it is no truth value)
            if matches!(self.blocks[b].term, Some(Term::Ret)) {
                self.blocks[b].term = Some(Term::Br(latch));
            }
            let held: Vec<u32> = self.blocks[b].phis.iter().chain(&self.blocks[b].body).copied().collect();
            for i in held {
                map_operands(&mut self.insts[i as usize].op, |v| {
                    if matches!(v, V::Inst(t) if threads.contains(t)) {
                        *v = thread;
                    }
                });
            }
        }
        debug_assert!(self.well_formed().is_ok(), "mesh fold: {:?}", self.well_formed());
        Some(Fold { preheader, header, latch })
    }

    /// Whether a way leads from `from` to `to` that does not enter `past`.
    fn leads(&self, from: usize, to: usize, past: usize) -> bool {
        let mut seen = vec![false; self.blocks.len()];
        let mut work = successors(self.blocks[from].term).to_vec();
        while let Some(b) = work.pop() {
            if b == past || std::mem::replace(&mut seen[b], true) {
                continue;
            }
            if b == to {
                return true;
            }
            work.extend(successors(self.blocks[b].term).iter().copied());
        }
        false
    }

    /// Moves ahead of the loop each buffer read, view and first-lane read that every iteration
    /// makes alike, with the arithmetic it needs, in order while [`MOST_KEPT`] allows. The
    /// program writes no memory, so a read gives the same wherever it stands.
    fn raise_shared_reads(&mut self, fold: &Fold) {
        let tree = self.dominator_tree();
        let effects = self.effects();
        let ahead = |b: usize| Self::dominates(&tree.idom, b, fold.preheader);
        // the values there ahead of the loop (all but the lane's own index are the wave's)
        let mut steady = HashSet::new();
        for &b in tree.order.iter().filter(|&&b| ahead(b)) {
            let held = &self.blocks[b];
            steady.extend(held.phis.iter().chain(&held.body).filter(|&&i| {
                !self.call_name(i).starts_with("flattenedThreadId")
            }));
        }
        let mut uses: HashMap<u32, usize> = HashMap::new();
        for &b in tree.order.iter().filter(|&&b| !ahead(b)) {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(d) = v {
                        *uses.entry(d).or_default() += 1;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(d), ..)) = self.blocks[b].term {
                *uses.entry(d).or_default() += 1;
            }
        }
        // arithmetic of steady values, by where it stands
        let mut made: HashMap<u32, (usize, usize)> = HashMap::new();
        let mut raised: Vec<(usize, u32)> = Vec::new();
        let (mut rank, mut kept) = (0, 0);
        'blocks: for &b in &tree.order {
            // every iteration runs the block, once
            if ahead(b)
                || b == fold.latch
                || b != fold.header && self.leads(fold.header, fold.latch, b)
                || self.leads(b, b, fold.latch)
                || !Self::dominates(&tree.idom, fold.header, b)
            {
                continue;
            }
            for &i in &self.blocks[b].body {
                rank += 1;
                if self.reads_any(i, |d| !steady.contains(&d) && !made.contains_key(&d)) {
                    continue;
                }
                let name = self.call_name(i);
                let read = ["rawBufferLoad", "bufferLoad", "cbufferLoadLegacy", "createHandle", "annotateHandle", "waveReadLaneFirst"]
                    .iter()
                    .any(|n| name.starts_with(n));
                if !read {
                    if self.class(&effects, i) == Effect::Pure {
                        made.insert(i, (rank, b));
                    }
                    continue;
                }
                let mut group = vec![(rank, b, i)];
                let mut at = 0;
                while at < group.len() {
                    for_each_operand(&self.insts[group[at].2 as usize].op, |v| {
                        if let V::Inst(d) = v
                            && let Some(&(rank, b)) = made.get(&d)
                            && !group.iter().any(|g| g.2 == d)
                        {
                            group.push((rank, b, d));
                        }
                    });
                    at += 1;
                }
                group.sort_unstable();
                // what the loop still reads of them holds registers all through it
                let within = |d: u32| {
                    let mut n = 0;
                    for &(_, _, i) in &group {
                        for_each_operand(&self.insts[i as usize].op, |v| n += usize::from(v == V::Inst(d)));
                    }
                    n
                };
                let cost: usize = group
                    .iter()
                    .filter(|&&(_, _, d)| uses.get(&d).copied().unwrap_or(0) > within(d))
                    .map(|&(_, _, d)| match &self.types[self.insts[d as usize].ty.0 as usize] {
                        TypeDef::Struct(_, fields) => fields.len().clamp(1, 4),
                        _ => 1,
                    })
                    .sum();
                if kept + cost > MOST_KEPT {
                    break 'blocks;
                }
                kept += cost;
                for (_, b, d) in group {
                    made.remove(&d);
                    steady.insert(d);
                    raised.push((b, d));
                }
            }
        }
        for (b, i) in raised {
            self.blocks[b].body.retain(|&x| x != i);
            self.blocks[fold.preheader].body.push(i);
        }
    }

    fn callee(&self, i: u32) -> Option<usize> {
        match self.insts[i as usize].op {
            Op::Call(f, _) => Some(f as usize),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Counts from a read of the group's record (of the thread's own where `own_counts`), then
    /// one vertex and one primitive a thread from another record of the group.
    fn program(own_counts: bool) -> (Module, Ty) {
        let mut m = Module::default();
        let (void, i) = (m.void(), m.int(32));
        let loaded = m.named_struct("dx.types.ResRet.i32", vec![i; 5]);
        let [first, every] = [m.new_block(), m.new_block()];
        let [zero, one] = [m.i32(0), m.i32(1)];
        let thread = m.emit_dx_op(first, "flattenedThreadIdInGroup.i32", Attr::ReadNone, i, 96, &[]);
        let group = m.emit_dx_op(first, "groupId.i32", Attr::ReadNone, i, 94, &[zero]);
        let at = if own_counts { thread } else { group };
        let counts = m.emit_dx_op(first, "rawBufferLoad.i32", Attr::ReadOnly, loaded, 139, &[at]);
        let [v, p] = [0, 1].map(|k| m.extract(first, counts, k));
        m.emit_dx_op(first, "setMeshOutputCounts", Attr::NoUnwind, void, 168, &[v, p]);
        m.terminate(first, Term::Br(every));
        let shared = m.bin(every, Bin::Add, group, one);
        let shared = m.emit_dx_op(every, "rawBufferLoad.i32", Attr::ReadOnly, loaded, 139, &[shared]);
        let shared = m.extract(every, shared, 0);
        let own = m.bin(every, Bin::Add, shared, thread);
        m.emit_dx_op(every, "storeVertexOutput.i32", Attr::NoUnwind, void, 171, &[zero, zero, zero, own, thread]);
        m.emit_dx_op(every, "emitIndices", Attr::NoUnwind, void, 169, &[thread, zero, one, one]);
        m.terminate(every, Term::Ret);
        (m, i)
    }

    #[test]
    fn a_group_becomes_one_wave_and_makes_what_it_shares_once() {
        let (mut m, i) = program(false);
        assert!(m.fold_mesh_waves(4, i, 0));
        // calls of a name: in the loop, and in all
        let calls = |name: &str| {
            let (mut looped, mut all) = (0, 0);
            for (b, blk) in m.blocks.iter().enumerate().filter(|(b, _)| m.reached()[*b]) {
                let n = blk.body.iter().filter(|&&i| m.call_name(i).starts_with(name)).count();
                all += n;
                looped += if m.leads(b, b, usize::MAX) { n } else { 0 };
            }
            (looped, all)
        };
        assert_eq!(calls("rawBufferLoad"), (0, 2));
        assert_eq!(calls("setMeshOutputCounts"), (0, 1));
        assert_eq!(calls("flattenedThreadId"), (0, 1));
        assert_eq!(calls("storeVertexOutput"), (1, 1));
        assert_eq!(calls("emitIndices"), (1, 1));
    }

    #[test]
    fn counts_of_the_threads_own_are_left_alone() {
        let (mut m, i) = program(true);
        let blocks = m.blocks.len();
        assert!(!m.fold_mesh_waves(4, i, 0));
        assert_eq!(m.blocks.len(), blocks);
    }
}
