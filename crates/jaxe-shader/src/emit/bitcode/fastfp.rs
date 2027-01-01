//! `JAXE_FAST_FP` ([`crate::emit::fast_fp`]): which 32-bit float operations the writer
//! gives LLVM's fast-math flags, so that the driver's compiler may fuse and reorder them.
//!
//! With the switch off nothing here marks anything and the module is written as before,
//! record for record.
//!
//! An f32 sum, difference, product or quotient is written with the flags unless it is in
//! the strict set ([`Module::exact_fp_insts`]), was made in a strict scope, or is a
//! negation (`±0 - x`, the lowering's sign flip, which must stay a flip). The strict set:
//! - the backward cone of each output a pass compares or a rasterizer reads as geometry
//!   ([`strict_kind`]: position, render-target and viewport index, clip and cull distances,
//!   coverage, depth, a culled primitive), so a depth-equal pass sees the same bits every
//!   time;
//! - the backward cone of every discard's condition: an alpha-tested depth prepass and the
//!   equal-depth pass after it keep or drop the same pixels at the threshold;
//! - the backward cone of every NaN or infinity test: `fcmp ord`/`uno`, `isSpecialFloat`,
//!   and the tests the lowering spells on a float's bits (`is_nan_f32` and the console's own
//!   bit tests: an and or or with a mask holding the whole exponent, a shift of the exponent
//!   down, a field extract, an integer compare with an infinity's bits), from the float the
//!   bits were cast from;
//! - a group-shared load in a cone takes every store's value in (once);
//! - every quotient, and every sum, difference and product of a value that may be an
//!   infinity or a NaN by what makes it ([`Module::may_be_infinite`]: a quotient, `exp2`,
//!   `log2`, `rsqrt`, a constant that is no finite number).
//!
//! The code of a strict scope ([`Module::strict_scope`]) is never written with flags: the
//! ray and node test (`emit/intersect.rs`) and the ray queries (`emit/rayquery.rs`) do their
//! float operations in a fixed order on purpose. A value of the scope that the clean-up
//! merges into an earlier one with the same operands makes that one strict too
//! ([`Module::keep_strict`]).
//!
//! By DexterZoo.

use super::{Bin, Cast, Module, Op, TypeDef, V, for_each_operand, pred};

/// DXIL semantic kinds whose outputs' backward cones stay strict: position (3),
/// render-target and viewport array index (4, 5), clip and cull distance (6, 7), coverage (14),
/// depth and its less-equal and greater-equal forms (17 to 19) and a mesh program's culled
/// primitive (30). No tessellation factor: the translator makes no hull program (no
/// `storePatchConstant`, whose ids would be those of a signature of their own).
pub(crate) fn strict_kind(kind: u8) -> bool {
    matches!(kind, 3..=7 | 14 | 17..=19 | 30)
}

/// How many steps [`Module::may_be_infinite`] looks back: a value passes through a
/// register as a cast to the integer and one back, two steps.
const NON_FINITE_STEPS: u32 = 4;

/// How many joins, selects and casts a test on a float's bits is followed back through to
/// the cast from the float.
const BITS_STEPS: u32 = 4;

/// What [`Module`] keeps for `JAXE_FAST_FP`.
#[derive(Default, Clone)]
pub(super) struct FastState {
    /// The flags written on a float operation that may have them (0: none).
    pub(super) flags: u8,
    /// How many strict scopes are open ([`Module::strict_scope`]).
    scope: u32,
    /// By instruction: made in a strict scope (shorter than the instructions: the rest were not).
    scoped: Vec<bool>,
    /// Signature ids of the outputs, and of a mesh program's primitive outputs, whose
    /// backward cones stay strict ([`strict_kind`]).
    outputs: Vec<u32>,
    prims: Vec<u32>,
}

impl FastState {
    /// Instruction `i` was just made.
    #[inline]
    pub(super) fn made(&mut self, i: u32) {
        if self.scope > 0 {
            let i = i as usize;
            if self.scoped.len() <= i {
                self.scoped.resize(i + 1, false);
            }
            self.scoped[i] = true;
        }
    }

    /// Whether instruction `i` was made in a strict scope.
    pub(super) fn scoped(&self, i: u32) -> bool {
        self.scoped.get(i as usize).copied().unwrap_or(false)
    }
}

impl Module {
    /// `JAXE_FAST_FP`: the flags to write on the float operations that may have them
    /// ([`crate::emit::FastFp::flags`]; 0, the default, writes none).
    pub fn set_fast_flags(&mut self, flags: u8) {
        self.fast.flags = flags;
    }

    /// The signature ids of the outputs and of the primitive outputs whose backward cones
    /// stay strict ([`strict_kind`]).
    pub fn set_exact_outputs(&mut self, outputs: Vec<u32>, prims: Vec<u32>) {
        self.fast.outputs = outputs;
        self.fast.prims = prims;
    }

    /// Opens (`true`) or closes (`false`) a strict scope: the instructions made while one is
    /// open are never written with fast-math flags. Nothing is kept while `JAXE_FAST_FP` is
    /// off.
    pub fn strict_scope(&mut self, open: bool) {
        if !crate::emit::fast_fp().on() {
            return;
        }
        if open {
            self.fast.scope += 1;
        } else {
            self.fast.scope = self.fast.scope.saturating_sub(1);
        }
    }

    /// The clean-up replaced instruction `gone` by `kept`, an earlier one computing the same:
    /// `kept` stays exact if `gone` had to.
    pub(super) fn keep_strict(&mut self, gone: u32, kept: V) {
        if let V::Inst(k) = kept
            && self.fast.scoped(gone)
            && !self.fast.scoped(k)
        {
            let k = k as usize;
            if self.fast.scoped.len() <= k {
                self.fast.scoped.resize(k + 1, false);
            }
            self.fast.scoped[k] = true;
        }
    }

    /// By instruction: written with the flags of [`Self::set_fast_flags`]. Empty when they are 0.
    pub(super) fn fast_insts(&self) -> Vec<bool> {
        if self.fast.flags == 0 {
            return Vec::new();
        }
        let strict = self.exact_fp_insts();
        (0..self.insts.len() as u32)
            .map(|i| self.fast_bin(i, &strict))
            .collect()
    }

    fn is_f32(&self, ty: super::Ty) -> bool {
        matches!(self.types[ty.0 as usize], TypeDef::Float)
    }

    /// Whether `a - b` is the lowering's negation: `a` a zero of either sign.
    fn is_negation(&self, a: V) -> bool {
        self.float_bits(a)
            .is_some_and(|bits| bits & 0x7FFF_FFFF == 0)
    }

    /// Whether `v` may be an infinity or a NaN by what makes it: an f32 quotient, `exp2`,
    /// `log2` or `rsqrt` (`dx.op.unary.f32` 21, 23, 25), or a constant that is no finite
    /// number; through `fabs`, negation, selects, joins and casts, `steps` steps back.
    pub(crate) fn may_be_infinite(&self, v: V, steps: u32) -> bool {
        let V::Inst(i) = v else {
            return self.f32_value(v).is_some_and(|x| !x.is_finite());
        };
        let inst = &self.insts[i as usize];
        let back = |w: V| steps > 0 && self.may_be_infinite(w, steps - 1);
        match &inst.op {
            Op::Bin(Bin::SDiv, ..) => self.is_f32(inst.ty),
            Op::Bin(Bin::Sub, a, b) if self.is_f32(inst.ty) && self.is_negation(*a) => back(*b),
            Op::Call(f, args) if self.funcs[*f as usize].name == "dx.op.unary.f32" => {
                match args.first().and_then(|&op| self.int_value(op)) {
                    Some(21 | 23 | 25) => true,
                    Some(6) => args.get(1).is_some_and(|&x| back(x)),
                    _ => false,
                }
            }
            Op::Select(_, t, f) => back(*t) || back(*f),
            Op::Phi(arms) => arms.iter().any(|&(a, _)| back(a)),
            Op::Cast(Cast::Bitcast, x) => back(*x),
            _ => false,
        }
    }

    /// The cast from an f32 that the integer `v` is, through joins, selects and casts
    /// (`steps` deep), each one found marked by `mark`.
    fn bits_of_float(&self, v: V, steps: u32, mark: &mut impl FnMut(V)) {
        let V::Inst(i) = v else { return };
        match &self.insts[i as usize].op {
            Op::Cast(Cast::Bitcast, x) if self.is_f32(self.type_of(*x)) => mark(v),
            _ if steps == 0 => {}
            Op::Cast(Cast::Bitcast, x) => self.bits_of_float(*x, steps - 1, mark),
            Op::Select(_, t, f) => {
                self.bits_of_float(*t, steps - 1, mark);
                self.bits_of_float(*f, steps - 1, mark);
            }
            Op::Phi(arms) => {
                for &(a, _) in arms {
                    self.bits_of_float(a, steps - 1, mark);
                }
            }
            _ => {}
        }
    }

    /// The integer operand of instruction `i` when `i` tests a float's class on its bits:
    /// an and or or with a constant holding the whole exponent (0x7F800000: `is_nan_f32`'s
    /// magnitude, an exponent mask), a shift right by 23 to 30 (the exponent brought down), a
    /// field extract (`dx.op.tertiary.i32` 51, 52), or an integer compare with a constant whose
    /// magnitude is an infinity's or a NaN's.
    fn bits_test(&self, i: u32) -> Option<V> {
        let k = |v: V| self.int_value(v).map(|x| x as u32);
        match &self.insts[i as usize].op {
            Op::Bin(Bin::And | Bin::Or, a, b) => match (k(*a), k(*b)) {
                (_, Some(m)) if m & 0x7F80_0000 == 0x7F80_0000 => Some(*a),
                (Some(m), _) if m & 0x7F80_0000 == 0x7F80_0000 => Some(*b),
                _ => None,
            },
            Op::Bin(Bin::LShr | Bin::AShr, a, b) => {
                k(*b).filter(|s| (23..=30).contains(s)).map(|_| *a)
            }
            Op::Cmp(p, a, b) if *p >= pred::EQ => match (k(*a), k(*b)) {
                (_, Some(m)) if m & 0x7FFF_FFFF >= 0x7F80_0000 => Some(*a),
                (Some(m), _) if m & 0x7FFF_FFFF >= 0x7F80_0000 => Some(*b),
                _ => None,
            },
            Op::Call(f, args) if self.funcs[*f as usize].name == "dx.op.tertiary.i32" => {
                match args.first().and_then(|&op| self.int_value(op)) {
                    Some(51 | 52) => args.get(3).copied(),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// By instruction: whether its f32 operations stay strict (see the module's notes).
    pub(super) fn exact_fp_insts(&self) -> Vec<bool> {
        let mut strict = vec![false; self.insts.len()];
        let mut work: Vec<u32> = Vec::new();
        let mark = |v: V, strict: &mut [bool], work: &mut Vec<u32>| {
            if let V::Inst(i) = v
                && !strict[i as usize]
            {
                strict[i as usize] = true;
                work.push(i);
            }
        };
        let mut stores = false;
        let wanted = |sig: Option<&V>, ids: &[u32]| {
            sig.and_then(|&s| self.int_value(s))
                .is_some_and(|id| u32::try_from(id).is_ok_and(|id| ids.contains(&id)))
        };
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                let inst = &self.insts[i as usize];
                match &inst.op {
                    Op::Store(..) => stores = true,
                    Op::Bin(Bin::SDiv, ..) if self.is_f32(inst.ty) => strict[i as usize] = true,
                    Op::Bin(Bin::Add | Bin::Sub | Bin::Mul, a, b)
                        if self.is_f32(inst.ty)
                            && (self.may_be_infinite(*a, NON_FINITE_STEPS)
                                || self.may_be_infinite(*b, NON_FINITE_STEPS)) =>
                    {
                        strict[i as usize] = true
                    }
                    Op::Cmp(p, a, b) if matches!(*p, pred::ORD | pred::UNO) => {
                        mark(*a, &mut strict, &mut work);
                        mark(*b, &mut strict, &mut work);
                    }
                    Op::Call(f, args) => {
                        let name = self.funcs[*f as usize].name.as_str();
                        let value = args.get(4).copied();
                        let output = (name.starts_with("dx.op.storeOutput.")
                            || name.starts_with("dx.op.storeVertexOutput."))
                            && wanted(args.get(1), &self.fast.outputs);
                        let prim = name.starts_with("dx.op.storePrimitiveOutput.")
                            && wanted(args.get(1), &self.fast.prims);
                        if (output || prim)
                            && let Some(v) = value
                        {
                            mark(v, &mut strict, &mut work);
                        } else if name == "dx.op.discard"
                            && let Some(&cond) = args.get(1)
                        {
                            mark(cond, &mut strict, &mut work);
                        } else if name.starts_with("dx.op.isSpecialFloat.")
                            && let Some(&v) = args.get(1)
                        {
                            mark(v, &mut strict, &mut work);
                        }
                    }
                    _ => {}
                }
                if let Some(bits) = self.bits_test(i) {
                    self.bits_of_float(bits, BITS_STEPS, &mut |cast| {
                        mark(cast, &mut strict, &mut work)
                    });
                }
            }
        }
        let mut shared_taken = false;
        while let Some(i) = work.pop() {
            let op = &self.insts[i as usize].op;
            if matches!(op, Op::Load(..)) && stores && !shared_taken {
                shared_taken = true;
                for blk in &self.blocks {
                    for &s in &blk.body {
                        if let Op::Store(_, v) = self.insts[s as usize].op {
                            mark(v, &mut strict, &mut work);
                        }
                    }
                }
            }
            for_each_operand(op, |v| mark(v, &mut strict, &mut work));
        }
        strict
    }

    /// Whether instruction `i` is written with the flags: an f32 sum, difference, product or
    /// quotient that is not in `strict`, not made in a strict scope, and no negation.
    fn fast_bin(&self, i: u32, strict: &[bool]) -> bool {
        let inst = &self.insts[i as usize];
        let Op::Bin(op, a, _) = inst.op else {
            return false;
        };
        matches!(op, Bin::Add | Bin::Sub | Bin::Mul | Bin::SDiv)
            && self.is_f32(inst.ty)
            && !strict[i as usize]
            && !self.fast.scoped(i)
            && !(op == Bin::Sub && self.is_negation(a))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Attr, Bin, Cast, Module, V, pred};

    /// One block with a float read from memory, and the questions the tests ask of it.
    struct Bench {
        m: Module,
        block: usize,
        input: V,
    }

    impl Bench {
        fn new(flags: u8) -> Self {
            let mut m = Module::default();
            m.set_fast_flags(flags);
            let block = m.new_block();
            let float = m.float();
            let global = m.global("input", float, 3);
            let input = m.load(block, global);
            Self { m, block, input }
        }

        fn op(&mut self, op: Bin, a: V, b: V) -> V {
            self.m.bin(self.block, op, a, b)
        }

        fn number(&mut self, x: f32) -> V {
            self.m.f32(x.to_bits())
        }

        /// The input times `x`: a product nothing else of the test depends on.
        fn scaled(&mut self, x: f32) -> V {
            let x = self.number(x);
            self.op(Bin::Mul, self.input, x)
        }

        fn call(&mut self, name: &str, attr: Attr, returns_float: bool, args: Vec<V>) -> V {
            let returns = if returns_float {
                self.m.float()
            } else {
                self.m.void()
            };
            let types = args.iter().map(|&a| self.m.type_of(a)).collect();
            let ty = self.m.func_ty(returns, types);
            let f = self.m.function(name, ty, Some(attr), false);
            self.m.call(self.block, f, args)
        }

        /// Which of `values` are written with the flags.
        fn flagged<const N: usize>(&self, values: [V; N]) -> [bool; N] {
            let fast = self.m.fast_insts();
            values.map(|v| matches!(v, V::Inst(i) if fast.get(i as usize) == Some(&true)))
        }
    }

    #[test]
    fn without_flags_no_instruction_is_listed() {
        let mut t = Bench::new(0);
        t.scaled(3.0);
        assert!(t.m.fast_insts().is_empty());
    }

    #[test]
    fn sums_and_products_take_the_flags_a_sign_flip_does_not() {
        let mut t = Bench::new(0x1f);
        let product = t.scaled(3.0);
        let sum = t.op(Bin::Add, product, t.input);
        let (plus, minus) = (t.number(0.0), t.number(-0.0));
        let flip = t.op(Bin::Sub, plus, sum);
        let flip_back = t.op(Bin::Sub, minus, sum);
        assert_eq!(
            t.flagged([product, sum, flip, flip_back]),
            [true, true, false, false]
        );
    }

    #[test]
    fn what_may_be_infinite_is_left_exact() {
        let mut t = Bench::new(0x1f);
        let numerator = t.number(1.0);
        let quotient = t.op(Bin::SDiv, numerator, t.input);
        let of_quotient = t.op(Bin::Mul, quotient, t.input);
        // `log2`, then the same through a register: to an integer and back.
        let log2 = t.m.i32(23);
        let log = t.call("dx.op.unary.f32", Attr::ReadNone, true, vec![log2, t.input]);
        let of_log = t.op(Bin::Mul, log, t.input);
        let (int, float) = (t.m.int(32), t.m.float());
        let stored = t.m.cast(t.block, Cast::Bitcast, log, int);
        let loaded = t.m.cast(t.block, Cast::Bitcast, stored, float);
        let of_register = t.op(Bin::Add, loaded, t.input);
        let free = t.scaled(0.25);
        assert_eq!(
            t.flagged([quotient, of_quotient, of_log, of_register, free]),
            [false, false, false, false, true]
        );
    }

    #[test]
    fn what_a_nan_test_reads_is_left_exact() {
        let mut t = Bench::new(0x1f);
        // The comparison with itself, two operations back.
        let first = t.scaled(3.0);
        let second = t.op(Bin::Add, first, t.input);
        t.m.cmp(t.block, pred::UNO, second, second);
        // The test spelled on the bits: the magnitude above an infinity's.
        let other = t.scaled(5.0);
        let int = t.m.int(32);
        let bits = t.m.cast(t.block, Cast::Bitcast, other, int);
        let (sign_off, infinity) = (t.m.i32(0x7FFF_FFFF), t.m.i32(0x7F80_0000));
        let magnitude = t.op(Bin::And, bits, sign_off);
        t.m.cmp(t.block, pred::IUGT, magnitude, infinity);
        let free = t.scaled(7.0);
        assert_eq!(
            t.flagged([first, second, other, free]),
            [false, false, false, true]
        );
    }

    #[test]
    fn an_exact_output_holds_its_own_operations_only() {
        let mut t = Bench::new(0x1f);
        let (position, colour) = (t.scaled(3.0), t.scaled(5.0));
        for (signature, value) in [position, colour].into_iter().enumerate() {
            let args = vec![
                t.m.i32(5),
                t.m.i32(signature as u32),
                t.m.i32(0),
                t.m.i8(0),
                value,
            ];
            t.call("dx.op.storeOutput.f32", Attr::NoUnwind, false, args);
        }
        t.m.set_exact_outputs(vec![0], Vec::new());
        assert_eq!(t.flagged([position, colour]), [false, true]);
    }

    #[test]
    fn a_discard_holds_what_its_condition_reads() {
        let mut t = Bench::new(0x1f);
        let alpha = t.scaled(0.5);
        let threshold = t.number(0.5);
        let below = t.m.cmp(t.block, pred::OLT, alpha, threshold);
        let opcode = t.m.i32(82);
        t.call("dx.op.discard", Attr::NoUnwind, false, vec![opcode, below]);
        let free = t.scaled(7.0);
        assert_eq!(t.flagged([alpha, free]), [false, true]);
    }

    #[test]
    fn a_twin_of_a_strict_scope_becomes_exact_when_it_replaces_it() {
        let mut t = Bench::new(0x1f);
        let outside = t.scaled(3.0);
        t.m.fast.scope += 1;
        let inside = t.scaled(3.0);
        t.m.fast.scope -= 1;
        assert_eq!(t.flagged([outside, inside]), [true, false]);
        let V::Inst(gone) = inside else {
            panic!("a product is an instruction")
        };
        t.m.keep_strict(gone, outside);
        assert_eq!(t.flagged([outside]), [false]);
    }

    #[test]
    fn the_exact_kinds_are_geometry_coverage_depth_and_culling() {
        let exact: Vec<u8> = (0..64).filter(|&k| super::strict_kind(k)).collect();
        assert_eq!(exact, [3, 4, 5, 6, 7, 14, 17, 18, 19, 30]);
    }
}
