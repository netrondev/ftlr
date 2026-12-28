//! 128-bit integers as pairs of words, and conversions between scalar types.

use ftl_ir::{Bin, Callee, Cmp, Conv, Linkage, Op, Param, Sig, Ty, Un, Value as V};
use rustc_codegen_ssa::common::IntPredicate as P;
use rustc_codegen_ssa::traits::OverflowOp;

use crate::builder::Builder;
use crate::types::{Sc, Type, Value};

const W: Type = Type::S(Sc::Int(128));

impl Builder<'_, '_> {
    fn b(&mut self, op: Bin, a: V, b: V) -> V {
        self.emit(Op::Bin(op, a, b), Ty::I64)
    }
    fn c(&mut self, op: Cmp, a: V, b: V) -> V {
        self.emit(Op::Cmp(op, a, b), Ty::I8)
    }
    pub fn k64(&mut self, k: u64) -> V {
        self.emit(Op::Const(k), Ty::I64)
    }

    /// Calls a runtime function that takes and returns whole registers or `i128`s.
    fn wide_call(&mut self, name: &str, args: &[(&[Param], &[V])], rets: Vec<Ty>) -> V {
        let sym = self.cx.symbol(name, Linkage::Import);
        let params = args.iter().flat_map(|a| a.0.iter().copied()).collect();
        let vals: Vec<V> = args.iter().flat_map(|a| a.1.iter().copied()).collect();
        let ty = rets.first().copied();
        self.push(Op::Call { callee: Callee::Sym(sym), sig: Box::new(Sig { params, rets }), args: vals.into(), pad: 0 }, ty)
    }
    fn wide_result(&mut self, r: V, ty: Type) -> Value {
        let hi = self.emit(Op::Hi(r), Ty::I64);
        Value::Two(ty, r, hi)
    }

    pub fn wide_bin(&mut self, op: Bin, x: Value, y: Value) -> Value {
        let ty = x.ty();
        if matches!(op, Bin::Shl | Bin::Shr | Bin::Sar) {
            return self.wide_shift(op, x, y);
        }
        let ((al, ah), (bl, bh)) = (self.two(x), self.two(y));
        let (lo, hi) = match op {
            Bin::And | Bin::Or | Bin::Xor => (self.b(op, al, bl), self.b(op, ah, bh)),
            Bin::Add => {
                let lo = self.b(Bin::Add, al, bl);
                let c = self.c(Cmp::Ult, lo, al);
                let c = self.emit(Op::Conv(Conv::ZExt, c), Ty::I64);
                let hi = self.b(Bin::Add, ah, bh);
                (lo, self.b(Bin::Add, hi, c))
            }
            Bin::Sub => {
                let lo = self.b(Bin::Sub, al, bl);
                let c = self.c(Cmp::Ult, al, bl);
                let c = self.emit(Op::Conv(Conv::ZExt, c), Ty::I64);
                let hi = self.b(Bin::Sub, ah, bh);
                (lo, self.b(Bin::Sub, hi, c))
            }
            Bin::Mul => {
                let lo = self.b(Bin::Mul, al, bl);
                let hi = self.b(Bin::UMulHi, al, bl);
                let x = self.b(Bin::Mul, al, bh);
                let y = self.b(Bin::Mul, ah, bl);
                let hi = self.b(Bin::Add, hi, x);
                (lo, self.b(Bin::Add, hi, y))
            }
            Bin::SDiv | Bin::UDiv | Bin::SRem | Bin::URem => {
                let name = match op {
                    Bin::SDiv => "__divti3",
                    Bin::UDiv => "__udivti3",
                    Bin::SRem => "__modti3",
                    _ => "__umodti3",
                };
                let p = [Param::Lo128, Param::Hi128];
                let r = self.wide_call(name, &[(&p, &[al, ah]), (&p, &[bl, bh])], vec![Ty::I64; 2]);
                return self.wide_result(r, ty);
            }
            _ => rustc_span::bug!("i128 {op:?}"),
        };
        Value::Two(ty, lo, hi)
    }

    fn wide_shift(&mut self, op: Bin, x: Value, n: Value) -> Value {
        let (lo, hi) = self.two(x);
        let n = self.two(n).0;
        let (k63, one, k64) = (self.k64(63), self.k64(1), self.k64(64));
        // The bits that cross over move by 1 and then by 63 - s, since a shift by 64 does nothing.
        let s = self.b(Bin::And, n, k63);
        let rest = self.b(Bin::Xor, s, k63);
        let big = self.b(Bin::And, n, k64);
        let zero = self.k64(0);
        let big = self.c(Cmp::Ne, big, zero);
        let (near, far, back) = if op == Bin::Shl { (lo, hi, Bin::Shr) } else { (hi, lo, Bin::Shl) };
        let out = self.b(op, near, s);
        let cross = self.b(back, near, one);
        let cross = self.b(back, cross, rest);
        let kept = self.b(if op == Bin::Shl { Bin::Shl } else { Bin::Shr }, far, s);
        let mixed = self.b(Bin::Or, kept, cross);
        let fill = if op == Bin::Sar { self.b(Bin::Sar, hi, k63) } else { zero };
        let far = self.emit(Op::Select { cond: big, t: out, f: mixed }, Ty::I64);
        let near = self.emit(Op::Select { cond: big, t: fill, f: out }, Ty::I64);
        if op == Bin::Shl { Value::Two(x.ty(), near, far) } else { Value::Two(x.ty(), far, near) }
    }

    pub fn wide_cmp(&mut self, p: P, x: Value, y: Value) -> V {
        let ((al, ah), (bl, bh)) = (self.two(x), self.two(y));
        if matches!(p, P::IntEQ | P::IntNE) {
            let l = self.b(Bin::Xor, al, bl);
            let h = self.b(Bin::Xor, ah, bh);
            let d = self.b(Bin::Or, l, h);
            let zero = self.k64(0);
            return self.c(if matches!(p, P::IntEQ) { Cmp::Eq } else { Cmp::Ne }, d, zero);
        }
        let (high, low) = match p {
            P::IntUGT => (Cmp::Ugt, Cmp::Ugt),
            P::IntUGE => (Cmp::Ugt, Cmp::Uge),
            P::IntULT => (Cmp::Ult, Cmp::Ult),
            P::IntULE => (Cmp::Ult, Cmp::Ule),
            P::IntSGT => (Cmp::Sgt, Cmp::Ugt),
            P::IntSGE => (Cmp::Sgt, Cmp::Uge),
            P::IntSLT => (Cmp::Slt, Cmp::Ult),
            _ => (Cmp::Slt, Cmp::Ule),
        };
        let same = self.c(Cmp::Eq, ah, bh);
        let h = self.c(high, ah, bh);
        let l = self.c(low, al, bl);
        self.emit(Op::Select { cond: same, t: l, f: h }, Ty::I8)
    }

    /// The wrapped result and whether it overflowed.
    pub fn wide_overflow(&mut self, op: OverflowOp, signed: bool, x: Value, y: Value) -> (Value, V) {
        if op == OverflowOp::Mul {
            let ((al, ah), (bl, bh)) = (self.two(x), self.two(y));
            let flag = self.temp(4, 4);
            let name = if signed { "__rust_i128_mulo" } else { "__rust_u128_mulo" };
            let p = [Param::Lo128, Param::Hi128];
            let args: &[(&[Param], &[V])] = &[(&p, &[al, ah]), (&p, &[bl, bh]), (&[Param::Val(Ty::PTR)], &[flag])];
            let r = self.wide_call(name, args, vec![Ty::I64; 2]);
            let r = self.wide_result(r, x.ty());
            let o = self.emit(Op::Load(flag), Ty::I32);
            let zero = self.emit(Op::Const(0), Ty::I32);
            return (r, self.c(Cmp::Ne, o, zero));
        }
        let add = op == OverflowOp::Add;
        let r = self.wide_bin(if add { Bin::Add } else { Bin::Sub }, x, y);
        let o = if !signed {
            if add { self.wide_cmp(P::IntULT, r, x) } else { self.wide_cmp(P::IntULT, x, y) }
        } else {
            // Overflow is a result whose sign differs from what both operands ask for.
            let (a, b, h) = (self.two(x).1, self.two(y).1, self.two(r).1);
            let p = self.b(Bin::Xor, a, h);
            let q = self.b(Bin::Xor, if add { b } else { a }, if add { h } else { b });
            let s = self.b(Bin::And, p, q);
            let zero = self.k64(0);
            self.c(Cmp::Slt, s, zero)
        };
        (r, o)
    }

    /// Integer to integer of any width; also takes pointers and `bool`.
    pub fn resize(&mut self, v: Value, to: Sc, signed: bool) -> Value {
        let from = v.ty().sc();
        let (fb, tb) = (from.bits(), to.bits());
        if fb == tb || matches!(v, Value::Undef(_)) {
            return self.retag(v, to);
        }
        if let Value::Const(_, k) = v {
            let up = 128 - fb;
            return Value::int(to, if signed { ((k << up) as i128 >> up) as u128 } else { k });
        }
        if tb < fb {
            let x = if from.is_wide() { self.two(v).0 } else { self.one(v) };
            let mut x = self.fit(x, to.ir());
            if to == Sc::Bool {
                let one = self.emit(Op::Const(1), Ty::I8);
                x = self.emit(Op::Bin(Bin::And, x, one), Ty::I8);
            }
            return Value::One(to, x);
        }
        let x = self.one(v);
        let wide = if to.is_wide() { Ty::I64 } else { to.ir() };
        let mut x = if fb == from.ir().bits() || (fb == 1 && !signed) {
            self.extend(x, wide, signed)
        } else {
            // The value does not fill its register.
            let x = self.fit(x, Ty::I64);
            let k = self.k64(64 - fb as u64);
            let x = self.b(Bin::Shl, x, k);
            let x = self.b(if signed { Bin::Sar } else { Bin::Shr }, x, k);
            self.fit(x, wide)
        };
        if !to.is_wide() {
            return Value::One(to, x);
        }
        x = self.fit(x, Ty::I64);
        let hi = if signed {
            let k = self.k64(63);
            self.b(Bin::Sar, x, k)
        } else {
            self.k64(0)
        };
        Value::Two(Type::S(to), x, hi)
    }
    fn extend(&mut self, x: V, to: Ty, signed: bool) -> V {
        if self.ty_of(x) == to {
            return x;
        }
        self.emit(Op::Conv(if signed { Conv::SExt } else { Conv::ZExt }, x), to)
    }
    /// Changes the register type, leaving the upper bits unspecified.
    pub fn fit(&mut self, x: V, to: Ty) -> V {
        let from = self.ty_of(x);
        match from.size().cmp(&to.size()) {
            _ if from == to => x,
            std::cmp::Ordering::Less => self.emit(Op::Conv(Conv::ZExt, x), to),
            std::cmp::Ordering::Equal => self.emit(Op::Conv(Conv::Bitcast, x), to),
            std::cmp::Ordering::Greater => self.emit(Op::Conv(Conv::Trunc, x), to),
        }
    }

    pub fn int_to_float(&mut self, v: Value, to: Sc, signed: bool) -> Value {
        if !matches!(to, Sc::F32 | Sc::F64) {
            return self.trap("arithmetic on f16 and f128", Type::S(to));
        }
        if v.ty().sc().is_wide() {
            let (l, h) = self.two(v);
            let name = match (signed, to) {
                (true, Sc::F32) => "__floattisf",
                (true, _) => "__floattidf",
                (false, Sc::F32) => "__floatuntisf",
                (false, _) => "__floatuntidf",
            };
            let r = self.wide_call(name, &[(&[Param::Lo128, Param::Hi128], &[l, h])], vec![to.ir()]);
            return Value::One(to, r);
        }
        let v = self.resize(v, Sc::Int(64), signed);
        let x = self.one(v);
        Value::One(to, self.emit(Op::Conv(if signed { Conv::SIToF } else { Conv::UIToF }, x), to.ir()))
    }

    /// Saturates, and gives 0 for NaN.
    pub fn float_to_int(&mut self, v: Value, to: Sc, signed: bool) -> Value {
        let from = v.ty().sc();
        if !matches!(from, Sc::F32 | Sc::F64) {
            return self.trap("arithmetic on f16 and f128", Type::S(to));
        }
        let x = self.one(v);
        if to.is_wide() {
            // These saturate by themselves.
            let name = match (signed, from) {
                (true, Sc::F32) => "__fixsfti",
                (true, _) => "__fixdfti",
                (false, Sc::F32) => "__fixunssfti",
                (false, _) => "__fixunsdfti",
            };
            let r = self.wide_call(name, &[(&[Param::Val(from.ir())], &[x])], vec![Ty::I64; 2]);
            return self.wide_result(r, W);
        }
        let bits = to.bits();
        let float = |s: &mut Self, f: f64| {
            let k = if from == Sc::F32 { (f as f32).to_bits() as u64 } else { f.to_bits() };
            s.emit(Op::Const(k), from.ir())
        };
        let conv = if signed || bits < 64 { Conv::FToSI } else { Conv::FToUI };
        let r = self.emit(Op::Conv(conv, x), Ty::I64);
        let limit = 2f64.powi(if signed { bits as i32 - 1 } else { bits as i32 });
        let max = (to.mask() >> signed as u32) as u64;
        let (limit_v, max) = (float(self, limit), self.k64(max));
        let over = self.c(Cmp::FGe, x, limit_v);
        let r = self.emit(Op::Select { cond: over, t: max, f: r }, Ty::I64);
        let zero = self.k64(0);
        let r = if signed {
            let (low, min) = (float(self, -limit), self.k64((-1i64 << (bits - 1)) as u64));
            let under = self.c(Cmp::FLe, x, low);
            let r = self.emit(Op::Select { cond: under, t: min, f: r }, Ty::I64);
            let number = self.c(Cmp::FEq, x, x);
            self.emit(Op::Select { cond: number, t: r, f: zero }, Ty::I64)
        } else {
            let fz = float(self, 0.0);
            let positive = self.c(Cmp::FGt, x, fz);
            self.emit(Op::Select { cond: positive, t: r, f: zero }, Ty::I64)
        };
        Value::One(to, self.fit(r, to.ir()))
    }

    pub fn count_bits(&mut self, op: Un, v: Value) -> Value {
        let u32_ = Sc::Int(32);
        let s = v.ty().sc();
        if !s.is_wide() {
            let x = self.one(v);
            let r = self.emit(Op::Un(op, x), s.ir());
            return self.resize(Value::One(Sc::Int(s.ir().bits() as u16), r), u32_, false);
        }
        let (lo, hi) = self.two(v);
        let l = self.emit(Op::Un(op, lo), Ty::I64);
        let h = self.emit(Op::Un(op, hi), Ty::I64);
        let r = if op == Un::Popcnt {
            self.b(Bin::Add, l, h)
        } else {
            let (first, near, far) = if op == Un::Clz { (hi, h, l) } else { (lo, l, h) };
            let (zero, k) = (self.k64(0), self.k64(64));
            let far = self.b(Bin::Add, far, k);
            let empty = self.c(Cmp::Eq, first, zero);
            self.emit(Op::Select { cond: empty, t: far, f: near }, Ty::I64)
        };
        self.resize(Value::One(Sc::Int(64), r), u32_, false)
    }

    pub fn byte_swap(&mut self, v: Value) -> Value {
        let s = v.ty().sc();
        if !s.is_wide() {
            let x = self.one(v);
            return Value::One(s, self.emit(Op::Un(Un::Bswap, x), s.ir()));
        }
        let (lo, hi) = self.two(v);
        let l = self.emit(Op::Un(Un::Bswap, hi), Ty::I64);
        let h = self.emit(Op::Un(Un::Bswap, lo), Ty::I64);
        Value::Two(v.ty(), l, h)
    }

    pub fn bit_reverse(&mut self, v: Value) -> Value {
        let half = |s: &mut Self, x: V| {
            let mut x = s.emit(Op::Un(Un::Bswap, x), Ty::I64);
            for (n, mask) in [(4, 0x0f0f_0f0f_0f0f_0f0f), (2, 0x3333_3333_3333_3333), (1, 0x5555_5555_5555_5555)] {
                let (n, mask) = (s.k64(n), s.k64(mask));
                let a = s.b(Bin::Shr, x, n);
                let a = s.b(Bin::And, a, mask);
                let b = s.b(Bin::And, x, mask);
                let b = s.b(Bin::Shl, b, n);
                x = s.b(Bin::Or, a, b);
            }
            x
        };
        let s = v.ty().sc();
        if s.is_wide() {
            let (lo, hi) = self.two(v);
            let (l, h) = (half(self, hi), half(self, lo));
            return Value::Two(v.ty(), l, h);
        }
        let x = self.one(v);
        let x = self.fit(x, Ty::I64);
        let r = half(self, x);
        let k = self.k64(64 - s.bits() as u64);
        let r = self.b(Bin::Shr, r, k);
        Value::One(s, self.fit(r, s.ir()))
    }
}
