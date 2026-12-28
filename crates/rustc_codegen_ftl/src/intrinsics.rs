//! Compiler intrinsics. Vector ones work lane by lane through memory.

use ftl_ir::{Bin, Op, Un, Value as V};
use rustc_abi::{Align, BackendRepr, Size};
use rustc_ast::{InlineAsmOptions, InlineAsmTemplatePiece};
use rustc_codegen_ssa::RetagInfo;
use rustc_codegen_ssa::common::{IntPredicate as P, RealPredicate as R};
use rustc_codegen_ssa::mir::IntrinsicResult;
use rustc_codegen_ssa::mir::operand::{OperandRef, OperandValue};
use rustc_codegen_ssa::mir::place::{PlaceRef, PlaceValue};
use rustc_codegen_ssa::traits::*;
use rustc_middle::ty::layout::{HasTyCtxt, LayoutOf, TyAndLayout};
use rustc_middle::ty::{self, Instance, Intrinsic, Ty};
use rustc_span::{Span, bug};

use crate::builder::Builder;
use crate::types::{FnSig, Sc, Type, Value, signed};
use crate::vector::Lane;

type Arg<'tcx> = OperandRef<'tcx, Value>;

/// A vector in memory that is only read.
#[derive(Copy, Clone)]
struct Lanes<'tcx> {
    p: V,
    n: u64,
    ty: Ty<'tcx>,
    sc: Sc,
}

impl<'a, 'tcx> Builder<'a, 'tcx> {
    fn lanes(&mut self, a: &Arg<'tcx>) -> Lanes<'tcx> {
        let (n, ty, sc) = self.vector(a.layout);
        let p = match a.val {
            OperandValue::Immediate(v) => self.mem(v),
            OperandValue::Ref(p) => self.one(p.llval),
            _ => bug!("vector operand {a:?}"),
        };
        Lanes { p, n, ty, sc }
    }
    fn vector(&self, l: TyAndLayout<'tcx>) -> (u64, Ty<'tcx>, Sc) {
        let (n, ty) = l.ty.simd_size_and_type(self.tcx);
        let Type::S(sc) = Type::immediate(self.cx.layout_of(ty)) else { bug!("vector of {ty}") };
        (n, ty, sc.in_memory())
    }
    fn lane(&mut self, v: Lanes<'tcx>, k: u64) -> Value {
        let q = self.offset(v.p, (k * v.sc.size()) as i64);
        self.load_sc(v.sc, q)
    }
    /// Whether the mask lane, 0 or all ones, is set.
    fn mask(&mut self, m: Lanes<'tcx>, k: u64) -> Value {
        let x = self.lane(m, k);
        self.icmp(P::IntNE, x, Value::Const(m.sc, 0))
    }
    fn put_lane(&mut self, p: V, k: u64, v: Value) {
        let q = self.offset(p, (k * v.ty().size()) as i64);
        self.store_at(v, q);
    }
    /// Turns a temporary into an operand of the given type.
    fn operand(&mut self, p: V, l: TyAndLayout<'tcx>) -> OperandValue<Value> {
        match l.backend_repr {
            _ if l.is_zst() => OperandValue::ZeroSized,
            BackendRepr::SimdVector { .. } => OperandValue::Immediate(Value::Mem(Type::immediate(l), p)),
            _ => {
                let place = PlaceValue::new_sized(Value::One(Sc::Ptr, p), Align::from_bytes(16).unwrap());
                self.load_operand(PlaceRef { val: place, layout: l }).val
            }
        }
    }
    /// Builds a vector one lane at a time.
    fn build_lanes(&mut self, l: TyAndLayout<'tcx>, mut f: impl FnMut(&mut Self, u64) -> Value) -> OperandValue<Value> {
        let p = self.temp(l.size.bytes(), 16);
        for k in 0..self.vector(l).0 {
            let v = f(self, k);
            self.put_lane(p, k, v);
        }
        self.operand(p, l)
    }

    fn minmax(&mut self, x: Value, y: Value, signed: bool, max: bool) -> Value {
        let less = self.icmp(if signed { P::IntSLT } else { P::IntULT }, x, y);
        if max { self.select(less, y, x) } else { self.select(less, x, y) }
    }
    /// The number when the other operand is NaN.
    fn float_minmax(&mut self, x: Value, y: Value, max: bool) -> Value {
        let first = self.fcmp(if max { R::RealOGT } else { R::RealOLT }, x, y);
        let nan = self.fcmp(R::RealUNO, y, y);
        let first = self.or(first, nan);
        self.select(first, x, y)
    }
    fn saturating(&mut self, op: OverflowOp, signed: bool, x: Value, y: Value) -> Value {
        let s = x.ty().sc();
        let (r, over) = self.overflow(op, signed, x, y);
        let limit = if signed {
            // MAX, or MIN = !MAX when x is negative.
            let sign = self.ashr(x, Value::int(s, s.bits() as u128 - 1));
            self.xor(sign, Value::Const(s, s.mask() >> 1))
        } else {
            Value::Const(s, if op == OverflowOp::Add { s.mask() } else { 0 })
        };
        self.select(over, limit, r)
    }
    fn funnel(&mut self, left: bool, hi: Value, lo: Value, n: Value) -> Value {
        // The other half moves by 1 and then by width - 1 - n, so that n = 0 works.
        let s = hi.ty().sc();
        let n = self.resize(n, s, false);
        let top = Value::int(s, s.bits() as u128 - 1);
        let rest = self.sub(top, n);
        let one = Value::int(s, 1);
        if left {
            let a = self.shl(hi, n);
            let b = self.lshr(lo, one);
            let b = self.lshr(b, rest);
            self.or(a, b)
        } else {
            let a = self.lshr(lo, n);
            let b = self.shl(hi, one);
            let b = self.shl(b, rest);
            self.or(a, b)
        }
    }
    fn clmul(&mut self, x: Value, y: Value) -> Value {
        let s = x.ty().sc();
        let mut acc = Value::Const(s, 0);
        for k in 0..s.bits() as u128 {
            let k = Value::int(s, k);
            let bit = self.lshr(y, k);
            let bit = self.and(bit, Value::int(s, 1));
            let mask = self.neg(bit);
            let part = self.shl(x, k);
            let part = self.and(part, mask);
            acc = self.xor(acc, part);
        }
        acc
    }
    /// Float functions that take and return one type; `None` if the name is not one.
    fn float_fn(&mut self, name: &str, a: &[Value]) -> Option<Value> {
        let ty = a[0].ty();
        let c = match name {
            "fabs" => return Some(self.un(Un::FAbs, a[0])),
            "sqrt" => return Some(self.un(Un::FSqrt, a[0])),
            "fmuladd" => {
                let m = self.fmul(a[0], a[1]);
                return Some(self.fadd(m, a[2]));
            }
            "copysign" => {
                let int = Sc::Int(ty.sc().bits() as u16);
                let sign = Value::int(int, 1 << (int.bits() - 1));
                let (x, y) = (self.retag(a[0], int), self.retag(a[1], int));
                let x = self.and(x, Value::int(int, int.mask() >> 1));
                let y = self.and(y, sign);
                let r = self.or(x, y);
                return Some(self.retag(r, ty.sc()));
            }
            "powf" => "pow",
            "round_ties_even" => "rint",
            "scalbn" => "ldexp",
            "powi" => {
                let f = if ty == Type::S(Sc::F32) { "__powisf2" } else { "__powidf2" };
                return Some(if self.plain(ty) { self.call_c(f, a, ty) } else { self.odd(ty) });
            }
            "fma" | "floor" | "ceil" | "trunc" | "round" | "exp" | "exp2" | "log" | "log10" | "log2" | "sin" | "cos" => name,
            _ => return None,
        };
        Some(match ty {
            Type::S(Sc::F32) => self.call_c(&format!("{c}f"), a, ty),
            Type::S(Sc::F64) => self.call_c(c, a, ty),
            _ => self.odd(ty),
        })
    }
    fn plain(&self, t: Type) -> bool {
        matches!(t, Type::S(Sc::F32 | Sc::F64))
    }
    fn odd(&mut self, t: Type) -> Value {
        self.trap("arithmetic on f16 and f128", t)
    }
    /// A numeric `as` cast between lane types.
    fn cast_lane(&mut self, x: Value, from: Ty<'tcx>, to: Sc) -> Value {
        match (x.ty().sc(), to) {
            (a, b) if a == b => x,
            (Sc::F32, Sc::F64) => self.fpext(x, Type::S(to)),
            (Sc::F64, Sc::F32) => self.fptrunc(x, Type::S(to)),
            (a, b) if a.is_float() && b.is_float() => self.odd(Type::S(b)),
            (a, _) if a.is_float() => bug!("the signedness of the result is needed"),
            (_, b) if b.is_float() => self.int_to_float(x, b, signed(from)),
            _ => self.resize(x, to, signed(from)),
        }
    }
    fn memcmp(&mut self, a: Value, b: Value, n: Value) -> Value {
        self.call_c("memcmp", &[a, b, n], Type::S(Sc::Int(32)))
    }

    fn simd(&mut self, name: &str, inst: Instance<'tcx>, args: &[Arg<'tcx>], ret: TyAndLayout<'tcx>) -> Option<OperandValue<Value>> {
        let imm = |k: usize| args[k].immediate();
        let one = |v| Some(OperandValue::Immediate(v));
        let kind = |v: Lanes<'tcx>| match v.sc {
            Sc::F32 => Lane::F32,
            Sc::F64 => Lane::F64,
            s => Lane::Int(if s.is_float() { 0 } else { s.size() }, signed(v.ty)),
        };
        let bytes = ret.size.bytes();
        if name == "splat" {
            let x = args[0].immediate();
            let x = self.force(x);
            let x = self.from_immediate(x);
            let sc = self.vector(ret).2;
            if matches!(sc.size(), 1 | 2 | 4 | 8) && !sc.is_wide() {
                let y = self.one(x);
                if let Some(p) = self.vector_splat(bytes, sc.size(), y) {
                    if let Value::Const(_, k) = args[0].immediate() {
                        self.cx.splats.borrow_mut().insert((self.f, p), k);
                    }
                    return Some(self.operand(p, ret));
                }
            }
            return Some(self.build_lanes(ret, |_, _| x));
        }
        if name == "select_bitmask" {
            let (t, f) = (self.lanes(&args[1]), self.lanes(&args[2]));
            let bits = self.temp(args[0].layout.size.bytes(), 16);
            let place = PlaceValue::new_sized(Value::One(Sc::Ptr, bits), args[0].layout.align);
            args[0].val.store(self, PlaceRef { val: place, layout: args[0].layout });
            return Some(self.build_lanes(ret, |s, k| {
                let q = s.offset(bits, (k / 8) as i64);
                let byte = s.load_sc(Sc::Int(8), q);
                let bit = s.and(byte, Value::int(Sc::Int(8), 1 << (k % 8)));
                let on = s.icmp(P::IntNE, bit, Value::int(Sc::Int(8), 0));
                let (a, b) = (s.lane(t, k), s.lane(f, k));
                s.select(on, a, b)
            }));
        }
        let x = self.lanes(&args[0]);
        let signed = signed(x.ty);
        let float = x.sc.is_float();

        let cmp = match name {
            "eq" => Some((P::IntEQ, P::IntEQ, R::RealOEQ)),
            "ne" => Some((P::IntNE, P::IntNE, R::RealUNE)),
            "lt" => Some((P::IntSLT, P::IntULT, R::RealOLT)),
            "le" => Some((P::IntSLE, P::IntULE, R::RealOLE)),
            "gt" => Some((P::IntSGT, P::IntUGT, R::RealOGT)),
            "ge" => Some((P::IntSGE, P::IntUGE, R::RealOGE)),
            _ => None,
        };
        if let Some((s_, u, f)) = cmp {
            let y = self.lanes(&args[1]);
            let out = self.vector(ret).2;
            if out.size() == x.sc.size()
                && let Some(p) = self.vector_compare(name, kind(x), bytes, x.p, y.p)
            {
                return Some(self.operand(p, ret));
            }
            return Some(self.build_lanes(ret, |s, k| {
                let (a, b) = (s.lane(x, k), s.lane(y, k));
                let c = if float { s.fcmp(f, a, b) } else { s.icmp(if signed { s_ } else { u }, a, b) };
                s.resize(c, out, true)
            }));
        }
        let bin = match name {
            "add" => Some((Bin::Add, Bin::FAdd)),
            "sub" => Some((Bin::Sub, Bin::FSub)),
            "mul" => Some((Bin::Mul, Bin::FMul)),
            "div" => Some((if signed { Bin::SDiv } else { Bin::UDiv }, Bin::FDiv)),
            "rem" if !float => Some((if signed { Bin::SRem } else { Bin::URem }, Bin::FDiv)),
            "shl" => Some((Bin::Shl, Bin::Shl)),
            "shr" => Some((if signed { Bin::Sar } else { Bin::Shr }, Bin::Shr)),
            "and" => Some((Bin::And, Bin::And)),
            "or" => Some((Bin::Or, Bin::Or)),
            "xor" => Some((Bin::Xor, Bin::Xor)),
            _ => None,
        };
        if let Some((i, f)) = bin {
            let y = self.lanes(&args[1]);
            if let Some(p) = self.vector_binary(name, kind(x), bytes, x.p, y.p) {
                return Some(self.operand(p, ret));
            }
            if let Bin::Shl | Bin::Shr | Bin::Sar = i {
                let by = match args[1].val {
                    OperandValue::Immediate(Value::Lanes(_, id)) => {
                        let by = self.cx.lanes.borrow()[id as usize].clone();
                        match by[0] {
                            Value::Const(_, k) if by.iter().all(|v| matches!(v, Value::Const(_, j) if *j == k)) => Some(k),
                            _ => None,
                        }
                    }
                    _ => self.cx.splats.borrow().get(&(self.f, y.p)).copied(),
                };
                if let Some(k) = by
                    && k < x.sc.bits() as u128
                    && let Some(p) = self.vector_shift(i == Bin::Shl, kind(x), bytes, x.p, k as u8)
                {
                    return Some(self.operand(p, ret));
                }
            }
            return Some(self.build_lanes(ret, |s, k| {
                let (a, b) = (s.lane(x, k), s.lane(y, k));
                s.bin(if float { f } else { i }, a, b)
            }));
        }
        if let Some(op) = name.strip_prefix("reduce_") {
            if matches!(op, "all" | "any") {
                let mut acc = Value::Const(Sc::Bool, (op == "all") as u128);
                for k in 0..x.n {
                    let m = self.mask(x, k);
                    acc = if op == "all" { self.and(acc, m) } else { self.or(acc, m) };
                }
                return one(acc);
            }
            let ordered = op.ends_with("_ordered");
            let mut acc = if ordered { args[1].immediate() } else { self.lane(x, 0) };
            for k in !ordered as u64..x.n {
                let y = self.lane(x, k);
                acc = match op {
                    "add_ordered" | "add_unordered" => self.bin(if float { Bin::FAdd } else { Bin::Add }, acc, y),
                    "mul_ordered" | "mul_unordered" => self.bin(if float { Bin::FMul } else { Bin::Mul }, acc, y),
                    "and" => self.and(acc, y),
                    "or" => self.or(acc, y),
                    "xor" => self.xor(acc, y),
                    "min" | "max" if float => self.float_minmax(acc, y, op == "max"),
                    "min" | "max" => self.minmax(acc, y, signed, op == "max"),
                    _ => return None,
                };
            }
            return one(acc);
        }

        Some(match name {
            "bitmask" => {
                let p = self.temp(bytes, 16);
                if let Some(bits) = self.vector_bitmask(x.sc.size(), x.n * x.sc.size(), x.p) {
                    let ty = Sc::Int(8 * bytes as u16);
                    let bits = self.resize(Value::One(Sc::Int(64), bits), ty, false);
                    self.store_at(bits, p);
                    return Some(self.operand(p, ret));
                }
                for b in 0..bytes {
                    let mut acc = Value::int(Sc::Int(8), 0);
                    for k in 8 * b..x.n.min(8 * b + 8) {
                        // The sign bit of the lane, moved to its place in the byte.
                        let v = self.lane(x, k);
                        let v = self.lshr(v, Value::int(x.sc, x.sc.bits() as u128 - 1));
                        let v = self.resize(v, Sc::Int(8), false);
                        let v = self.shl(v, Value::int(Sc::Int(8), (k % 8) as u128));
                        acc = self.or(acc, v);
                    }
                    self.put_lane(p, b, acc);
                }
                self.operand(p, ret)
            }
            "shuffle" | "shuffle_const_generic" => {
                let y = self.lanes(&args[1]);
                let index: Vec<u64> = if name == "shuffle" {
                    let Value::Lanes(_, id) = args[2].immediate() else { return None };
                    let v = self.cx.lanes.borrow()[id as usize].clone();
                    v.iter().map(|&v| self.const_to_opt_uint(v).unwrap()).collect()
                } else {
                    inst.args[2].expect_const().to_branch().iter().map(|c| c.to_leaf().to_u32() as u64).collect()
                };
                if index.iter().any(|&i| i >= 2 * x.n) {
                    self.tcx.dcx().span_fatal(self.span, "ftl: shuffle index out of bounds");
                }
                if let Some(p) = self.vector_shuffle(x.sc.size(), x.n, x.p, y.p, &index) {
                    return Some(self.operand(p, ret));
                }
                self.build_lanes(ret, |s, k| {
                    let i = index[k as usize];
                    if i < x.n { s.lane(x, i) } else { s.lane(y, i - x.n) }
                })
            }
            "insert" | "insert_dyn" => {
                let p = self.temp(ret.size.bytes(), 16);
                self.copy(p, x.p, ret.size.bytes());
                let (i, v) = (imm(1), imm(2));
                let i = self.resize(i, Sc::Int(64), false);
                let q = self.gep(Size::from_bytes(x.sc.size()), Value::One(Sc::Ptr, p), i);
                let q = self.one(q);
                self.store_at(v, q);
                self.operand(p, ret)
            }
            "extract" | "extract_dyn" => {
                let i = imm(1);
                let i = self.resize(i, Sc::Int(64), false);
                let q = self.gep(Size::from_bytes(x.sc.size()), Value::One(Sc::Ptr, x.p), i);
                let q = self.one(q);
                OperandValue::Immediate(self.load_at(Type::immediate(ret), q))
            }
            "select" => {
                let (t, f) = (self.lanes(&args[1]), self.lanes(&args[2]));
                if x.sc.size() == t.sc.size()
                    && let Some(p) = self.vector_select(bytes, x.p, t.p, f.p)
                {
                    return Some(self.operand(p, ret));
                }
                self.build_lanes(ret, |s, k| {
                    let m = s.mask(x, k);
                    let (a, b) = (s.lane(t, k), s.lane(f, k));
                    s.select(m, a, b)
                })
            }
            "cast" | "as" | "cast_ptr" | "expose_provenance" | "with_exposed_provenance" => {
                let (_, to_ty, to) = self.vector(ret);
                self.build_lanes(ret, |s, k| {
                    let v = s.lane(x, k);
                    if float && !to.is_float() { s.float_to_int(v, to, crate::types::signed(to_ty)) } else { s.cast_lane(v, x.ty, to) }
                })
            }
            "neg" => self.build_lanes(ret, |s, k| {
                let v = s.lane(x, k);
                if float { s.fneg(v) } else { s.neg(v) }
            }),
            "bswap" | "bitreverse" | "ctlz" | "cttz" | "ctpop" => self.build_lanes(ret, |s, k| {
                let v = s.lane(x, k);
                let op = match name {
                    "bswap" => return s.byte_swap(v),
                    "bitreverse" => return s.bit_reverse(v),
                    "ctlz" => Un::Clz,
                    "cttz" => Un::Ctz,
                    _ => Un::Popcnt,
                };
                let n = s.count_bits(op, v);
                s.resize(n, x.sc, false)
            }),
            "saturating_add" | "saturating_sub" => {
                let y = self.lanes(&args[1]);
                if let Some(p) = self.vector_binary(name, kind(x), bytes, x.p, y.p) {
                    return Some(self.operand(p, ret));
                }
                let op = if name == "saturating_add" { OverflowOp::Add } else { OverflowOp::Sub };
                self.build_lanes(ret, |s, k| {
                    let (a, b) = (s.lane(x, k), s.lane(y, k));
                    s.saturating(op, signed, a, b)
                })
            }
            "minimum_number_nsz" | "maximum_number_nsz" => {
                let y = self.lanes(&args[1]);
                self.build_lanes(ret, |s, k| {
                    let (a, b) = (s.lane(x, k), s.lane(y, k));
                    s.float_minmax(a, b, name == "maximum_number_nsz")
                })
            }
            "funnel_shl" | "funnel_shr" => {
                let (y, n) = (self.lanes(&args[1]), self.lanes(&args[2]));
                self.build_lanes(ret, |s, k| {
                    let (a, b, n) = (s.lane(x, k), s.lane(y, k), s.lane(n, k));
                    s.funnel(name == "funnel_shl", a, b, n)
                })
            }
            "carryless_mul" => {
                let y = self.lanes(&args[1]);
                self.build_lanes(ret, |s, k| {
                    let (a, b) = (s.lane(x, k), s.lane(y, k));
                    s.clmul(a, b)
                })
            }
            "arith_offset" => {
                let y = self.lanes(&args[1]);
                let pointee = x.ty.builtin_deref(true).unwrap();
                let size = self.cx.layout_of(pointee).size;
                self.build_lanes(ret, |s, k| {
                    let (a, b) = (s.lane(x, k), s.lane(y, k));
                    s.gep(size, a, b)
                })
            }
            "gather" | "masked_load" => {
                let gather = name == "gather";
                let m = if gather { self.lanes(&args[2]) } else { x };
                let old = if gather { x } else { self.lanes(&args[2]) };
                let ptrs = if gather { Some(self.lanes(&args[1])) } else { None };
                let base = if gather { None } else { Some(args[1].immediate()) };
                let out = self.temp(ret.size.bytes(), 16);
                self.copy(out, old.p, ret.size.bytes());
                for k in 0..m.n {
                    self.if_lane(m, k, |s| {
                        let p = s.lane_address(ptrs, base, old.sc, k);
                        let v = s.load_sc(old.sc, p);
                        s.put_lane(out, k, v);
                    });
                }
                self.operand(out, ret)
            }
            "scatter" | "masked_store" => {
                let scatter = name == "scatter";
                let vals = if scatter { x } else { self.lanes(&args[2]) };
                let m = if scatter { self.lanes(&args[2]) } else { x };
                let ptrs = if scatter { Some(self.lanes(&args[1])) } else { None };
                let base = if scatter { None } else { Some(args[1].immediate()) };
                for k in 0..m.n {
                    self.if_lane(m, k, |s| {
                        let p = s.lane_address(ptrs, base, vals.sc, k);
                        let v = s.lane(vals, k);
                        s.store_at(v, p);
                    });
                }
                OperandValue::ZeroSized
            }
            _ => {
                let f = match name {
                    "relaxed_fma" => "fma",
                    "fsqrt" | "fsin" | "fcos" | "fexp" | "fexp2" | "flog" | "flog2" | "flog10" => &name[1..],
                    "fabs" | "fma" | "floor" | "ceil" | "trunc" | "round" | "round_ties_even" => name,
                    _ => return None,
                };
                let all: Vec<_> = args.iter().map(|a| self.lanes(a)).collect();
                self.build_lanes(ret, |s, k| {
                    let v: Vec<_> = all.iter().map(|&a| s.lane(a, k)).collect();
                    s.float_fn(f, &v).unwrap()
                })
            }
        })
    }
    fn lane_address(&mut self, ptrs: Option<Lanes<'tcx>>, base: Option<Value>, sc: Sc, k: u64) -> V {
        match (ptrs, base) {
            (Some(p), _) => {
                let p = self.lane(p, k);
                self.one(p)
            }
            (_, Some(b)) => {
                let b = self.one(b);
                self.offset(b, (k * sc.size()) as i64)
            }
            _ => unreachable!(),
        }
    }
    /// Runs `f` only for a lane that is on: memory behind the others must not be touched.
    fn if_lane(&mut self, m: Lanes<'tcx>, k: u64, f: impl FnOnce(&mut Self)) {
        let on = self.mask(m, k);
        let cond = self.one(on);
        let (yes, next) = (self.block(), self.block());
        self.effect(Op::CondBr { cond, t: yes, f: next });
        self.go(yes);
        f(self);
        self.effect(Op::Br(next));
        self.go(next);
    }

    /// Runs machine code; gives the registers in `outs` as 64-bit values.
    fn raw(&mut self, code: &[u8], ins: &[(u8, V)], outs: &[u8]) -> Vec<Value> {
        let outs: Vec<_> = outs.iter().map(|&r| (r, self.temp(8, 8))).collect();
        self.effect(Op::Raw { code: code.into(), ins: ins.into(), outs: outs.clone().into() });
        outs.iter().map(|o| self.load_sc(Sc::Int(64), o.1)).collect()
    }
    /// The assembly that needs no assembler; `false` if this is something else.
    fn known_asm(&mut self, template: &[InlineAsmTemplatePiece], ops: &[InlineAsmOperandRef<'tcx, Self>]) -> bool {
        use InlineAsmOperandRef::{In, InOut, Out};
        let text: String = template.iter().map(|p| p.to_string()).collect();
        let text = text.trim();
        // A lone comment only stops the optimizer from seeing through its operands.
        let comment = text.starts_with("/*") && text.find("*/") == Some(text.len() - 2);
        if text.is_empty() || comment {
            if !ops.iter().all(|o| matches!(o, In { .. } | InOut { .. })) {
                return false;
            }
            for o in ops {
                if let InOut { in_value, out_place: Some(p), .. } = o {
                    in_value.val.store(self, *p);
                }
            }
            return true;
        }
        let lines: Vec<_> = text.split(['\n', ';']).map(str::trim).collect();
        if lines == ["mov {0:r}, rbx", "cpuid", "xchg {0:r}, rbx"]
            && let [Out { place: b, .. }, InOut { in_value: ia, out_place: a, .. }, InOut { in_value: ic, out_place: c, .. }, Out { place: d, .. }] = ops
        {
            let (ia, ic) = (self.one(ia.immediate()), self.one(ic.immediate()));
            // mov rsi, rbx; cpuid; xchg rsi, rbx
            let code = [0x48, 0x89, 0xde, 0x0f, 0xa2, 0x48, 0x87, 0xde];
            let r = self.raw(&code, &[(0, ia), (1, ic)], &[0, 6, 1, 2]);
            for (v, p) in r.into_iter().zip([a, b, c, d]) {
                if let Some(p) = p {
                    let v = self.resize(v, Sc::Int(32), false);
                    OperandValue::Immediate(v).store(self, *p);
                }
            }
            return true;
        }
        false
    }

    /// Instructions that `std::arch` reaches through LLVM's names.
    fn llvm(&mut self, name: &str, args: &[Arg<'tcx>], ret: TyAndLayout<'tcx>) -> OperandValue<Value> {
        if args.len() == 2 && args.iter().all(|a| a.layout.ty.is_simd()) && ret.ty.is_simd() {
            let (x, y) = (self.lanes(&args[0]), self.lanes(&args[1]));
            if let Some(p) = self.vector_named(name, ret.size.bytes(), x.p, y.p) {
                return self.operand(p, ret);
            }
        }
        match name {
            // Hints.
            "llvm.x86.sse2.pause" | "llvm.prefetch.p0" => return OperandValue::ZeroSized,
            "llvm.x86.xgetbv" => {
                let c = self.one(args[0].immediate());
                let r = self.raw(&[0x0f, 0x01, 0xd0], &[(1, c)], &[0, 2]);
                let hi = self.shl(r[1], Value::int(Sc::Int(64), 32));
                let lo = self.and(r[0], Value::int(Sc::Int(64), u32::MAX as u128));
                return OperandValue::Immediate(self.or(lo, hi));
            }
            "llvm.x86.sse2.pmulhu.w" | "llvm.x86.sse2.pmulh.w" | "llvm.x86.avx2.pmulhu.w" | "llvm.x86.avx2.pmulh.w" => {
                let (x, y) = (self.lanes(&args[0]), self.lanes(&args[1]));
                let signed = !name.contains("pmulhu");
                return self.build_lanes(ret, |s, k| {
                    let [a, b] = [x, y].map(|v| {
                        let v = s.lane(v, k);
                        s.resize(v, Sc::Int(32), signed)
                    });
                    let p = s.mul(a, b);
                    let p = s.lshr(p, Value::int(Sc::Int(32), 16));
                    s.resize(p, x.sc, false)
                });
            }
            "llvm.x86.sse2.mfence" | "llvm.x86.sse2.lfence" | "llvm.x86.sse.sfence" => {
                self.effect(Op::Fence);
                return OperandValue::ZeroSized;
            }
            "llvm.x86.ssse3.pshuf.b.128" | "llvm.x86.avx2.pshuf.b" => {
                let (x, i) = (self.lanes(&args[0]), self.lanes(&args[1]));
                let byte = Sc::Int(8);
                return self.build_lanes(ret, |s, k| {
                    // Within each 16 bytes; an index with the top bit set gives 0.
                    let i = s.lane(i, k);
                    let at = s.and(i, Value::int(byte, 15));
                    let at = s.resize(at, Sc::Int(64), false);
                    let base = s.offset(x.p, (k & !15) as i64);
                    let q = s.gep(Size::from_bytes(1), Value::One(Sc::Ptr, base), at);
                    let q = s.one(q);
                    let v = s.load_sc(byte, q);
                    let off = s.icmp(P::IntSLT, i, Value::int(byte, 0));
                    s.select(off, Value::int(byte, 0), v)
                });
            }
            "llvm.x86.sse.cmp.ps" | "llvm.x86.sse2.cmp.pd" => {
                let (x, y) = (self.lanes(&args[0]), self.lanes(&args[1]));
                let Some(kind) = self.const_to_opt_uint(args[2].immediate()) else { bug!("comparison kind") };
                let op = [R::RealOEQ, R::RealOLT, R::RealOLE, R::RealUNO, R::RealUNE, R::RealUGE, R::RealUGT, R::RealORD][kind as usize & 7];
                return self.build_lanes(ret, |s, k| {
                    let (a, b) = (s.lane(x, k), s.lane(y, k));
                    let c = s.fcmp(op, a, b);
                    let m = s.resize(c, Sc::Int(x.sc.bits() as u16), true);
                    s.retag(m, x.sc)
                });
            }
            "llvm.x86.sse2.psad.bw" | "llvm.x86.avx2.psad.bw" => {
                // The sum of absolute differences of each 8 bytes.
                let (x, y) = (self.lanes(&args[0]), self.lanes(&args[1]));
                return self.build_lanes(ret, |s, k| {
                    let mut acc = Value::int(Sc::Int(64), 0);
                    for j in 8 * k..8 * k + 8 {
                        let (a, b) = (s.lane(x, j), s.lane(y, j));
                        let (hi, lo) = (s.minmax(a, b, false, true), s.minmax(a, b, false, false));
                        let d = s.sub(hi, lo);
                        let d = s.resize(d, Sc::Int(64), false);
                        acc = s.add(acc, d);
                    }
                    acc
                });
            }
            _ => {}
        }
        self.trap(&format!("the instruction behind `{name}`"), Type::Void);
        self.poison(ret)
    }
    fn poison(&mut self, l: TyAndLayout<'tcx>) -> OperandValue<Value> {
        if l.is_zst() {
            return OperandValue::ZeroSized;
        }
        let p = self.temp(l.size.bytes(), l.align.bytes().max(16));
        self.operand(p, l)
    }

    fn intrinsic(
        &mut self,
        name: &str,
        inst: Instance<'tcx>,
        args: &[Arg<'tcx>],
        ret: TyAndLayout<'tcx>,
        place: Option<PlaceValue<Value>>,
    ) -> Option<IntrinsicResult<'tcx, Value>> {
        let imm = |k: usize| args[k].immediate();
        let done = Some(IntrinsicResult::Operand(OperandValue::ZeroSized));
        let int = args.first().map(|a| a.layout.ty).filter(|t| t.is_integral());
        let signed = int.is_some_and(signed);
        let v = match name {
            "is_val_statically_known" => self.const_bool(false),
            "select_unpredictable" => {
                let c = imm(0);
                match (args[1].val, args[2].val) {
                    (OperandValue::Ref(t), OperandValue::Ref(f)) => {
                        let p = self.select(c, t.llval, f.llval);
                        let from = OperandValue::Ref(PlaceValue::new_sized(p, t.align));
                        from.store(self, PlaceRef { val: place.unwrap(), layout: ret });
                        return Some(IntrinsicResult::WroteIntoPlace);
                    }
                    (OperandValue::Immediate(t), OperandValue::Immediate(f)) => self.select(c, t, f),
                    (OperandValue::Pair(a, b), OperandValue::Pair(x, y)) => {
                        let r = OperandValue::Pair(self.select(c, a, x), self.select(c, b, y));
                        return Some(IntrinsicResult::Operand(r));
                    }
                    _ => return done,
                }
            }
            "catch_unwind" => {
                // Panics do not unwind yet, so the call either returns or never does.
                self.call_sig(&FnSig::simple(&[Type::PTR], Type::Void), imm(0), &[imm(1)]);
                Value::int(Sc::Int(32), 0)
            }
            "volatile_load" => {
                let l = PlaceRef { val: PlaceValue::new_sized(imm(0), ret.align), layout: ret };
                let v = self.pinned(|s| s.load_operand(l));
                if let (OperandValue::Ref(_), Some(to)) = (v.val, place) {
                    v.val.store(self, PlaceRef { val: to, layout: ret });
                    return Some(IntrinsicResult::WroteIntoPlace);
                }
                return Some(IntrinsicResult::Operand(v.val));
            }
            "prefetch_read_data" | "prefetch_write_data" | "prefetch_read_instruction" | "prefetch_write_instruction" => {
                return done;
            }
            "carrying_mul_add" if ret.size.bytes() <= 16 => {
                let s = imm(0).ty().sc();
                let wide = Sc::Int(2 * s.bits() as u16);
                let [a, b, c, d] = [0, 1, 2, 3].map(|k| self.resize(imm(k), wide, signed));
                let r = self.mul(a, b);
                let r = self.add(r, c);
                let r = self.add(r, d);
                let low = self.resize(r, s, false);
                let high = self.lshr(r, Value::int(wide, s.bits() as u128));
                let high = self.resize(high, s, false);
                return Some(IntrinsicResult::Operand(OperandValue::Pair(low, high)));
            }
            "ctlz" | "ctlz_nonzero" => self.count_bits(Un::Clz, imm(0)),
            "cttz" | "cttz_nonzero" => self.count_bits(Un::Ctz, imm(0)),
            "ctpop" => self.count_bits(Un::Popcnt, imm(0)),
            "bswap" => self.byte_swap(imm(0)),
            "bitreverse" => self.bit_reverse(imm(0)),
            "carryless_mul" => self.clmul(imm(0), imm(1)),
            "integer_min" | "integer_max" => self.minmax(imm(0), imm(1), signed, name == "integer_max"),
            "saturating_add" => self.saturating(OverflowOp::Add, signed, imm(0), imm(1)),
            "saturating_sub" => self.saturating(OverflowOp::Sub, signed, imm(0), imm(1)),
            "unchecked_funnel_shl" => self.funnel(true, imm(0), imm(1), imm(2)),
            "unchecked_funnel_shr" => self.funnel(false, imm(0), imm(1), imm(2)),
            "minimum_number_nsz" | "maximum_number_nsz" => self.float_minmax(imm(0), imm(1), name == "maximum_number_nsz"),
            "raw_eq" => {
                let l = self.cx.layout_of(inst.args.type_at(0));
                match l.size.bytes() {
                    0 => self.const_bool(true),
                    n @ (1 | 2 | 4 | 8 | 16) => {
                        let t = Type::S(Sc::Int(8 * n as u16));
                        let (a, b) = (self.load(t, imm(0), l.align), self.load(t, imm(1), l.align));
                        self.icmp(P::IntEQ, a, b)
                    }
                    n => {
                        let c = self.memcmp(imm(0), imm(1), Value::int(Sc::Int(64), n as u128));
                        self.icmp(P::IntEQ, c, Value::int(Sc::Int(32), 0))
                    }
                }
            }
            "compare_bytes" => self.memcmp(imm(0), imm(1), imm(2)),
            "black_box" => {
                args[0].val.store(self, PlaceRef { val: place.unwrap(), layout: ret });
                return Some(IntrinsicResult::WroteIntoPlace);
            }
            _ if name.starts_with("simd_") => {
                let r = self.simd(&name[5..], inst, args, ret)?;
                return Some(match (r, place) {
                    (OperandValue::Ref(_), Some(to)) => {
                        r.store(self, PlaceRef { val: to, layout: ret });
                        IntrinsicResult::WroteIntoPlace
                    }
                    _ => IntrinsicResult::Operand(r),
                });
            }
            _ if args.first().is_some_and(|a| a.layout.ty.is_floating_point()) => {
                let vals: Vec<_> = args.iter().map(|a| a.immediate()).collect();
                self.float_fn(name, &vals)?
            }
            _ => return None,
        };
        Some(IntrinsicResult::Operand(OperandValue::Immediate(v)))
    }
}

impl<'tcx> IntrinsicCallBuilderMethods<'tcx> for Builder<'_, 'tcx> {
    fn codegen_intrinsic_call(
        &mut self,
        inst: Instance<'tcx>,
        args: &[Arg<'tcx>],
        ret: TyAndLayout<'tcx>,
        place: Option<PlaceValue<Value>>,
        span: Span,
    ) -> IntrinsicResult<'tcx, Value> {
        self.span = span;
        let def = self.tcx.intrinsic(inst.def_id()).unwrap();
        let r = match def.name {
            Intrinsic::Rustc(name) => match self.intrinsic(name.as_str(), inst, args, ret, place) {
                Some(r) => return r,
                None if !def.must_be_overridden => {
                    return IntrinsicResult::Fallback(ty::Instance::new_raw(inst.def_id(), inst.args));
                }
                None => {
                    self.trap(&format!("the intrinsic `{name}`"), Type::Void);
                    self.poison(ret)
                }
            },
            Intrinsic::Backend { llvm } => self.llvm(llvm.as_str(), args, ret),
        };
        match (r, place) {
            (OperandValue::Ref(_), Some(to)) => {
                r.store(self, PlaceRef { val: to, layout: ret });
                IntrinsicResult::WroteIntoPlace
            }
            _ => IntrinsicResult::Operand(r),
        }
    }

    fn codegen_llvm_intrinsic_call(&mut self, inst: Instance<'tcx>, args: &[Arg<'tcx>], place: Option<PlaceValue<Value>>, _: bool) -> Value {
        let tcx = self.tcx();
        let sig = inst.ty(tcx, ty::TypingEnv::fully_monomorphized()).fn_sig(tcx);
        let ret = self.cx.layout_of(tcx.instantiate_bound_regions_with_erased(sig).output());
        let r = self.llvm(tcx.symbol_name(inst).name, args, ret);
        match (r, place) {
            (OperandValue::ZeroSized, _) => Value::Undef(Type::Void),
            (_, Some(to)) => {
                r.store(self, PlaceRef { val: to, layout: ret });
                Value::Undef(Type::Void)
            }
            _ => OperandRef { val: r, layout: ret, move_annotation: None }.immediate_or_packed_pair(self),
        }
    }

    fn abort_immediate(&mut self) {
        self.effect(Op::Trap);
    }
    fn assume(&mut self, _: Value) {}
    fn expect(&mut self, cond: Value, _: bool) -> Value {
        cond
    }
    fn ctpop(&mut self, v: Value) -> Value {
        self.count_bits(Un::Popcnt, v)
    }
    fn type_checked_load(&mut self, _: Value, _: u64, _: &[u8]) -> Value {
        bug!("type checked loads need LTO")
    }
    fn va_start(&mut self, _: Value) {
        self.trap("defining a C-variadic function", Type::Void);
    }
    fn retag_mem(&mut self, _: Value, _: &RetagInfo<Value>) {}
    fn retag_reg(&mut self, ptr: Value, _: &RetagInfo<Value>) -> Value {
        ptr
    }
}

impl<'tcx> AsmBuilderMethods<'tcx> for Builder<'_, 'tcx> {
    fn codegen_inline_asm(
        &mut self,
        template: &[InlineAsmTemplatePiece],
        operands: &[InlineAsmOperandRef<'tcx, Self>],
        _: InlineAsmOptions,
        spans: &[Span],
        _: Instance<'_>,
        dest: Option<Self::BasicBlock>,
        _: Option<(Self::BasicBlock, Option<&()>)>,
    ) {
        if let Some(&s) = spans.first() {
            self.span = s;
        }
        if !self.known_asm(template, operands) {
            self.trap("inline assembly", Type::Void);
        }
        if let Some(b) = dest {
            self.br(b);
        }
    }
}
