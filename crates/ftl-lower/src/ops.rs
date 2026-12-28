//! Arithmetic, conversions and coercions.

use ftl_ir::{Bin, Callee, Cmp, Conv, Op, Param, Sig, Ty as I, Un, Value as V};
use ftl_syntax::Kind as K;
use ftl_types::tree::{Id, Show};
use ftl_types::ty::*;

use crate::Low;
use crate::body::{F, Place, Val};
use crate::inplace::flag;
use crate::known::{extend, mask};
use crate::{Abi, Item, Tag};

impl F<'_, '_> {
    pub fn is_signed(&self, t: Ty) -> bool {
        matches!(self.kind(t), Kind::Prim(3..=8))
    }
    pub fn is_float(&self, t: Ty) -> bool {
        matches!(self.kind(t), Kind::Prim(15..=18))
    }
    pub fn resize(&mut self, v: V, to: I, signed: bool) -> V {
        let from = self.f.ty(v);
        if from == to {
            v
        } else if let (Some(n), false) = (self.const_of(v), from.is_float() || to.is_float()) {
            let n = if signed { extend(from, n) as u64 } else { mask(from, n) };
            self.int(to, mask(to, n))
        } else if from.size() > to.size() {
            self.emit(Op::Conv(Conv::Trunc, v), to)
        } else {
            self.emit(Op::Conv(if signed { Conv::SExt } else { Conv::ZExt }, v), to)
        }
    }
    pub fn select(&mut self, cond: V, t: V, f: V) -> V {
        let ty = self.f.ty(t);
        self.emit(Op::Select { cond, t, f }, ty)
    }
    pub fn un(&mut self, op: Un, a: V) -> V {
        let ty = self.f.ty(a);
        self.emit(Op::Un(op, a), ty)
    }
    /// Whether arithmetic of the crate that is being compiled is checked.
    fn checks(&self, t: Ty) -> bool {
        let r = &self.l.c.r;
        let owner = self.tree.owner;
        let on = r.s.crates[r.defs[owner as usize].krate as usize].unit.overflow_checks || r.s.checked && self.l.flags(owner) & flag::CHECKED != 0;
        on && matches!(self.kind(t), Kind::Prim(_)) && !self.is_float(t)
    }
    /// An operator in the source, which may have to notice that the result does not fit.
    pub fn arithmetic(&mut self, op: K, x: Val, y: Val, t: Ty, u: Ty) -> Val {
        if !matches!(op, K::Add | K::Sub | K::Mul | K::Shl | K::Shr) || !self.checks(t) {
            return self.binary(op, x, y, t, u);
        }
        let name = match op {
            K::Add => "add",
            K::Sub => "sub",
            K::Mul => "mul",
            K::Shl => "shl",
            _ => "shr",
        };
        let (v, over) = if let K::Shl | K::Shr = op {
            let bits = match x {
                Val::One(a) => self.f.ty(a).bits() as u64,
                _ => 128,
            };
            let over = match y {
                Val::One(b) => {
                    let most = self.int(self.f.ty(b), bits);
                    self.cmp(Cmp::Uge, b, most)
                }
                _ => {
                    let (most, zero) = (self.word(bits), self.word(0));
                    self.wide_cmp(Cmp::Uge, y, Val::Two(most, zero))
                }
            };
            (None, over)
        } else {
            let op = match op {
                K::Add => Bin::Add,
                K::Sub => Bin::Sub,
                _ => Bin::Mul,
            };
            let (v, over) = self.overflow(op, self.is_signed(t), x, y);
            (Some(v), over)
        };
        self.panic_if(over, &format!("panic_const_{name}_overflow"));
        v.unwrap_or_else(|| self.binary(op, x, y, t, u))
    }
    /// `-x` in the source.
    pub fn negative(&mut self, v: Val, t: Ty) -> Val {
        if self.checks(t) {
            let over = match v {
                Val::One(a) => {
                    let i = self.f.ty(a);
                    let min = self.int(i, 1 << (i.bits() - 1));
                    self.cmp(Cmp::Eq, a, min)
                }
                _ => {
                    let (lo, hi) = (self.word(0), self.word(1 << 63));
                    self.wide_cmp(Cmp::Eq, v, Val::Two(lo, hi))
                }
            };
            self.panic_if(over, "panic_const_neg_overflow");
        }
        self.neg(v, t)
    }
    pub fn neg(&mut self, v: Val, t: Ty) -> Val {
        match v {
            Val::One(x) => Val::One(self.un(if self.f.ty(x).is_float() { Un::FNeg } else { Un::Neg }, x)),
            Val::Two(..) => {
                let zero = self.word(0);
                self.wide(Bin::Sub, Val::Two(zero, zero), v)
            }
            _ => {
                self.problem("the negative of this");
                self.anything(t)
            }
        }
    }
    pub fn not(&mut self, v: Val, t: Ty) -> Val {
        match v {
            Val::One(x) if t == BOOL => {
                let one = self.int(I::I8, 1);
                Val::One(self.bin(Bin::Xor, x, one))
            }
            Val::One(x) => Val::One(self.un(Un::Not, x)),
            Val::Two(x, y) => Val::Two(self.un(Un::Not, x), self.un(Un::Not, y)),
            v => v,
        }
    }
    /// An operator on built-in types.
    pub fn binary(&mut self, op: K, x: Val, y: Val, t: Ty, u: Ty) -> Val {
        let signed = self.is_signed(t);
        let float = self.is_float(t);
        let cmp = |float: bool| {
            Some(match (op, float, signed) {
                (K::Eq, true, _) => Cmp::FEq,
                (K::Ne, true, _) => Cmp::FNe,
                (K::Lt, true, _) => Cmp::FLt,
                (K::Le, true, _) => Cmp::FLe,
                (K::Gt, true, _) => Cmp::FGt,
                (K::Ge, true, _) => Cmp::FGe,
                (K::Eq, ..) => Cmp::Eq,
                (K::Ne, ..) => Cmp::Ne,
                (K::Lt, _, true) => Cmp::Slt,
                (K::Le, _, true) => Cmp::Sle,
                (K::Gt, _, true) => Cmp::Sgt,
                (K::Ge, _, true) => Cmp::Sge,
                (K::Lt, ..) => Cmp::Ult,
                (K::Le, ..) => Cmp::Ule,
                (K::Gt, ..) => Cmp::Ugt,
                (K::Ge, ..) => Cmp::Uge,
                _ => return None,
            })
        };
        match (x, y) {
            (Val::One(a), Val::One(b)) if float => {
                if let Some(c) = cmp(true) {
                    return Val::One(self.cmp(c, a, b));
                }
                let f = match op {
                    K::Add => Bin::FAdd,
                    K::Sub => Bin::FSub,
                    K::Mul => Bin::FMul,
                    K::Div => Bin::FDiv,
                    _ => {
                        let i = self.f.ty(a);
                        let name = if i == I::F32 { "fmodf" } else { "fmod" };
                        return Val::One(self.library(name, &[a, b], Some(i)));
                    }
                };
                Val::One(self.bin(f, a, b))
            }
            (Val::One(a), Val::One(_) | Val::Two(..)) => {
                let i = self.f.ty(a);
                let b = match y {
                    Val::One(b) | Val::Two(b, _) => b,
                    _ => unreachable!(),
                };
                if let Some(c) = cmp(false) {
                    return Val::One(self.cmp(c, a, b));
                }
                let b = match op {
                    K::Shl | K::Shr => {
                        let b = self.resize(b, i, false);
                        let mask = self.int(i, i.bits() as u64 - 1);
                        self.bin(Bin::And, b, mask)
                    }
                    _ => b,
                };
                if let K::Div | K::Rem = op {
                    self.check_division(op, Val::One(a), Val::One(b), signed, i.bits());
                }
                Val::One(self.bin(int_op(op, signed), a, b))
            }
            (Val::Two(..), _) if matches!(self.kind(t), Kind::Ptr(..) | Kind::Ref(..)) || !matches!(op, K::Shl | K::Shr) && cmp(false).is_some() => {
                match cmp(false) {
                    Some(c) => {
                        // The address of a pointer counts more than what goes with it.
                        let turn = |v: Val| match v {
                            Val::Two(p, m) if matches!(self.kind(t), Kind::Ptr(..) | Kind::Ref(..)) => Val::Two(m, p),
                            v => v,
                        };
                        let (x, y) = (turn(x), turn(y));
                        Val::One(self.wide_cmp(c, x, y))
                    }
                    None => x,
                }
            }
            (Val::Two(..), _) => {
                let y = match y {
                    Val::One(b) => {
                        let b = self.resize(b, I::I64, self.is_signed(u));
                        Val::Two(b, b)
                    }
                    y => y,
                };
                if let K::Div | K::Rem = op {
                    self.check_division(op, x, y, signed, 128);
                }
                self.wide(int_op(op, signed), x, y)
            }
            (Val::None, Val::None) => Val::One(self.int(I::I8, matches!(op, K::Eq | K::Le | K::Ge) as u64)),
            _ => {
                let text = self.l.c.show(t);
                self.problem(&format!("{op:?} of {text}"));
                Val::One(self.int(I::I8, 0))
            }
        }
    }
    fn check_division(&mut self, op: K, x: Val, y: Val, signed: bool, bits: u32) {
        let zero = match y {
            Val::One(b) => {
                let zero = self.int(self.f.ty(b), 0);
                self.cmp(Cmp::Eq, b, zero)
            }
            _ => {
                let z = self.word(0);
                self.wide_cmp(Cmp::Eq, y, Val::Two(z, z))
            }
        };
        let name = if op == K::Div { "div" } else { "rem" };
        self.panic_if(zero, &format!("panic_const_{name}_by_zero"));
        if !signed {
            return;
        }
        let over = match (x, y) {
            (Val::One(a), Val::One(b)) => {
                let i = self.f.ty(a);
                let min = self.int(i, 1 << (bits - 1));
                let ones = self.int(i, u64::MAX >> (64 - bits));
                let p = self.cmp(Cmp::Eq, a, min);
                let q = self.cmp(Cmp::Eq, b, ones);
                self.bin(Bin::And, p, q)
            }
            _ => {
                let (lo, hi, ones) = (self.word(0), self.word(1 << 63), self.word(u64::MAX));
                let p = self.wide_cmp(Cmp::Eq, x, Val::Two(lo, hi));
                let q = self.wide_cmp(Cmp::Eq, y, Val::Two(ones, ones));
                self.bin(Bin::And, p, q)
            }
        };
        self.panic_if(over, &format!("panic_const_{name}_overflow"));
    }
    /// Calls one of the functions of `core::panicking::panic_const`.
    pub fn panic_if(&mut self, bad: V, name: &str) {
        let (no, ok) = (self.new_block(), self.new_block());
        self.cond_br(bad, no, ok);
        self.at = no;
        match self.l.panic_const(name) {
            Some(f) => {
                self.call_fn(f, EMPTY, vec![], NEVER, None);
                self.stop();
            }
            None => self.trap(),
        }
        self.at = ok;
    }

    // 128 bits.

    fn wide_call(&mut self, name: &str, x: Val, y: Val) -> Val {
        let s = self.l.sym(Item::Foreign(name.into()));
        let (Val::Two(a, b), Val::Two(c, d)) = (x, y) else { return x };
        let sig = Sig { params: vec![Param::Lo128, Param::Hi128, Param::Lo128, Param::Hi128], rets: vec![I::I64, I::I64] };
        let op = Op::Call { callee: Callee::Sym(s), sig: Box::new(sig), args: [a, b, c, d].into(), pad: 0 };
        self.note(&op);
        let r = self.f.push(self.at, op, Some(I::I64));
        Val::Two(r, self.emit(Op::Hi(r), I::I64))
    }
    pub fn wide(&mut self, op: Bin, x: Val, y: Val) -> Val {
        let (Val::Two(al, ah), Val::Two(bl, bh)) = (x, y) else { return x };
        match op {
            Bin::And | Bin::Or | Bin::Xor => Val::Two(self.bin(op, al, bl), self.bin(op, ah, bh)),
            Bin::Add | Bin::Sub => {
                let lo = self.bin(op, al, bl);
                let c = if op == Bin::Add { self.cmp(Cmp::Ult, lo, al) } else { self.cmp(Cmp::Ult, al, bl) };
                let c = self.resize(c, I::I64, false);
                let hi = self.bin(op, ah, bh);
                Val::Two(lo, self.bin(op, hi, c))
            }
            Bin::Mul => {
                let lo = self.bin(Bin::Mul, al, bl);
                let hi = self.bin(Bin::UMulHi, al, bl);
                let p = self.bin(Bin::Mul, al, bh);
                let q = self.bin(Bin::Mul, ah, bl);
                let hi = self.bin(Bin::Add, hi, p);
                Val::Two(lo, self.bin(Bin::Add, hi, q))
            }
            Bin::SDiv => self.wide_call("__divti3", x, y),
            Bin::UDiv => self.wide_call("__udivti3", x, y),
            Bin::SRem => self.wide_call("__modti3", x, y),
            Bin::URem => self.wide_call("__umodti3", x, y),
            Bin::Shl | Bin::Shr | Bin::Sar => {
                // The bits that cross over move by 1 and then by 63 - n, since a shift by 64 does nothing.
                let (k63, one, k64, zero) = (self.word(63), self.word(1), self.word(64), self.word(0));
                let s = self.bin(Bin::And, bl, k63);
                let rest = self.bin(Bin::Xor, s, k63);
                let big = self.bin(Bin::And, bl, k64);
                let big = self.cmp(Cmp::Ne, big, zero);
                let (near, far, back) = if op == Bin::Shl { (al, ah, Bin::Shr) } else { (ah, al, Bin::Shl) };
                let out = self.bin(op, near, s);
                let cross = self.bin(back, near, one);
                let cross = self.bin(back, cross, rest);
                let kept = self.bin(if op == Bin::Shl { Bin::Shl } else { Bin::Shr }, far, s);
                let mixed = self.bin(Bin::Or, kept, cross);
                let fill = if op == Bin::Sar { self.bin(Bin::Sar, ah, k63) } else { zero };
                let far = self.select(big, out, mixed);
                let near = self.select(big, fill, out);
                if op == Bin::Shl { Val::Two(near, far) } else { Val::Two(far, near) }
            }
            _ => {
                self.problem("an operation on 128 bits");
                x
            }
        }
    }
    pub fn wide_cmp(&mut self, op: Cmp, x: Val, y: Val) -> V {
        let (Val::Two(al, ah), Val::Two(bl, bh)) = (x, y) else {
            self.problem("a comparison of pairs");
            return self.int(I::I8, 0);
        };
        if let Cmp::Eq | Cmp::Ne = op {
            let l = self.bin(Bin::Xor, al, bl);
            let h = self.bin(Bin::Xor, ah, bh);
            let d = self.bin(Bin::Or, l, h);
            let zero = self.word(0);
            return self.cmp(op, d, zero);
        }
        let (high, low) = match op {
            Cmp::Ugt => (Cmp::Ugt, Cmp::Ugt),
            Cmp::Uge => (Cmp::Ugt, Cmp::Uge),
            Cmp::Ult => (Cmp::Ult, Cmp::Ult),
            Cmp::Ule => (Cmp::Ult, Cmp::Ule),
            Cmp::Sgt => (Cmp::Sgt, Cmp::Ugt),
            Cmp::Sge => (Cmp::Sgt, Cmp::Uge),
            Cmp::Slt => (Cmp::Slt, Cmp::Ult),
            _ => (Cmp::Slt, Cmp::Ule),
        };
        let same = self.cmp(Cmp::Eq, ah, bh);
        let h = self.cmp(high, ah, bh);
        let l = self.cmp(low, al, bl);
        self.select(same, l, h)
    }
    /// The wrapped result, and whether it is not the real one.
    pub fn overflow(&mut self, op: Bin, signed: bool, x: Val, y: Val) -> (Val, V) {
        match (x, y) {
            (Val::One(a), Val::One(b)) => {
                let r = self.bin(op, a, b);
                let o = match (op, signed) {
                    (Bin::Add, true) => ftl_ir::Ovf::SAdd,
                    (Bin::Add, false) => ftl_ir::Ovf::UAdd,
                    (Bin::Sub, true) => ftl_ir::Ovf::SSub,
                    (Bin::Sub, false) => ftl_ir::Ovf::USub,
                    (_, true) => ftl_ir::Ovf::SMul,
                    (_, false) => ftl_ir::Ovf::UMul,
                };
                (Val::One(r), self.emit(Op::Ovf(o, a, b), I::I8))
            }
            (Val::Two(_, ah), Val::Two(_, bh)) if op != Bin::Mul => {
                let r = self.wide(op, x, y);
                let Val::Two(_, h) = r else { unreachable!() };
                let o = if !signed {
                    if op == Bin::Add { self.wide_cmp(Cmp::Ult, r, x) } else { self.wide_cmp(Cmp::Ult, x, y) }
                } else {
                    // Overflow is a result whose sign differs from what both operands ask for.
                    let p = self.bin(Bin::Xor, ah, h);
                    let q = if op == Bin::Add { self.bin(Bin::Xor, bh, h) } else { self.bin(Bin::Xor, ah, bh) };
                    let s = self.bin(Bin::And, p, q);
                    let zero = self.word(0);
                    self.cmp(Cmp::Slt, s, zero)
                };
                (r, o)
            }
            (Val::Two(al, ah), Val::Two(bl, bh)) if !signed => {
                // Of the four products, the highest must be 0, and the middle ones must fit.
                let r = self.wide(Bin::Mul, x, y);
                let zero = self.word(0);
                let p = self.cmp(Cmp::Ne, ah, zero);
                let q = self.cmp(Cmp::Ne, bh, zero);
                let both = self.bin(Bin::And, p, q);
                let m = self.emit(Op::Ovf(ftl_ir::Ovf::UMul, al, bh), I::I8);
                let n = self.emit(Op::Ovf(ftl_ir::Ovf::UMul, ah, bl), I::I8);
                let c = self.bin(Bin::Mul, al, bh);
                let d = self.bin(Bin::Mul, ah, bl);
                let mid = self.bin(Bin::Add, c, d);
                let top = self.bin(Bin::UMulHi, al, bl);
                let over = self.emit(Op::Ovf(ftl_ir::Ovf::UAdd, mid, top), I::I8);
                let mut o = self.bin(Bin::Or, both, m);
                o = self.bin(Bin::Or, o, n);
                (r, self.bin(Bin::Or, o, over))
            }
            _ => {
                // Divides again.
                let r = self.wide(Bin::Mul, x, y);
                let zero = self.word(0);
                let none = self.wide_cmp(Cmp::Eq, y, Val::Two(zero, zero));
                let out = self.alloca(1, 1);
                let no = self.int(I::I8, 0);
                self.store(out, no);
                let (go, end) = (self.new_block(), self.new_block());
                self.cond_br(none, end, go);
                self.at = go;
                let q = self.wide(Bin::SDiv, r, y);
                let mut o = self.wide_cmp(Cmp::Ne, q, x);
                let (ones, min) = (self.word(u64::MAX), self.word(1 << 63));
                let p = self.wide_cmp(Cmp::Eq, y, Val::Two(ones, ones));
                let q = self.wide_cmp(Cmp::Eq, x, Val::Two(zero, min));
                let special = self.bin(Bin::And, p, q);
                o = self.bin(Bin::Or, o, special);
                self.store(out, o);
                self.br(end);
                self.at = end;
                (r, self.load(out, I::I8))
            }
        }
    }

    // `as`.

    pub fn cast(&mut self, v: Val, from: Ty, to: Ty) -> Val {
        let l = self.layout(to);
        let (kf, kt) = (self.kind(from), self.kind(to));
        // A discriminant comes with the type that it has.
        let signed = match kf {
            Kind::Adt(d, _) => {
                let t = self.l.c.discriminant(d);
                self.is_signed(t)
            }
            _ => self.is_signed(from),
        };
        match (kf, kt) {
            (Kind::FnDef(d, args), _) => {
                let s = self.l.pointer_sym(d, args);
                let p = match s {
                    Some(s) => self.emit(Op::SymAddr(s), I::I64),
                    None => self.word(0),
                };
                return self.cast(Val::One(p), USIZE, to);
            }
            (Kind::Closure(..), _) => return self.coerce(v, from, to, None),
            (Kind::Ref(..) | Kind::Ptr(..), Kind::Ptr(..) | Kind::Ref(..)) => {
                return match (v, l.abi) {
                    (Val::Two(p, _), Abi::One(_)) => Val::One(p),
                    (Val::One(_), Abi::Two(..)) => self.coerce(v, from, to, None),
                    (Val::Two(p, m), Abi::Two(..)) => {
                        let (a, b) = (self.l.pointee(from), self.l.pointee(to));
                        let m = self.unsize_meta(a, b, Some(m));
                        Val::Two(p, m)
                    }
                    _ => v,
                };
            }
            _ => {}
        }
        match (v, l.abi) {
            (Val::One(x), Abi::One(i)) => {
                let j = self.f.ty(x);
                Val::One(match (j.is_float(), i.is_float()) {
                    (false, false) => self.resize(x, i, signed),
                    (true, true) if i == j => x,
                    (true, true) => self.emit(Op::Conv(if i == I::F64 { Conv::FExt } else { Conv::FTrunc }, x), i),
                    (false, true) => {
                        if j == I::I64 && !signed {
                            self.emit(Op::Conv(Conv::UIToF, x), i)
                        } else {
                            let x = self.resize(x, I::I64, signed);
                            self.emit(Op::Conv(Conv::SIToF, x), i)
                        }
                    }
                    (true, false) => {
                        let signed = self.is_signed(to);
                        self.float_to_int(x, i, signed)
                    }
                })
            }
            (Val::One(x), Abi::Two(..)) => {
                if self.f.ty(x).is_float() {
                    let f = self.f.ty(x);
                    return self.float_to_wide(x, f, self.is_signed(to));
                }
                let lo = self.resize(x, I::I64, signed);
                let hi = if signed {
                    let k = self.word(63);
                    self.bin(Bin::Sar, lo, k)
                } else {
                    self.word(0)
                };
                Val::Two(lo, hi)
            }
            (Val::Two(lo, hi), Abi::One(i)) => {
                if i.is_float() {
                    let name = match (signed, i) {
                        (true, I::F32) => "__floattisf",
                        (true, _) => "__floattidf",
                        (false, I::F32) => "__floatuntisf",
                        _ => "__floatuntidf",
                    };
                    let s = self.l.sym(Item::Foreign(name.into()));
                    let sig = Sig { params: vec![Param::Lo128, Param::Hi128], rets: vec![i] };
                    return Val::One(self.emit(Op::Call { callee: Callee::Sym(s), sig: Box::new(sig), args: [lo, hi].into(), pad: 0 }, i));
                }
                Val::One(self.resize(lo, i, false))
            }
            _ => v,
        }
    }
    /// Values outside of the range become its limits, and NaN becomes 0.
    fn float_to_int(&mut self, x: V, to: I, signed: bool) -> V {
        let bits = to.bits();
        if bits == 64 || signed && bits == 32 {
            return self.emit(Op::Conv(if signed { Conv::FToSI } else { Conv::FToUI }, x), to);
        }
        // By way of a larger type, that has the same limits or wider ones.
        let wide = if bits == 32 { I::I64 } else { I::I32 };
        let r = self.emit(Op::Conv(Conv::FToSI, x), wide);
        let (min, max) = if signed { (-1i64 << (bits - 1), (1i64 << (bits - 1)) - 1) } else { (0, (1i64 << bits) - 1) };
        let mask = u64::MAX >> (64 - wide.bits());
        let (min, max) = (self.int(wide, min as u64 & mask), self.int(wide, max as u64));
        let under = self.cmp(Cmp::Slt, r, min);
        let r = self.select(under, min, r);
        let over = self.cmp(Cmp::Sgt, r, max);
        let r = self.select(over, max, r);
        self.resize(r, to, false)
    }
    fn float_to_wide(&mut self, x: V, f: I, signed: bool) -> Val {
        let name = match (signed, f) {
            (true, I::F32) => "__fixsfti",
            (true, _) => "__fixdfti",
            (false, I::F32) => "__fixunssfti",
            _ => "__fixunsdfti",
        };
        let s = self.l.sym(Item::Foreign(name.into()));
        let sig = Sig { params: vec![Param::Val(f)], rets: vec![I::I64, I::I64] };
        let r = self.emit(Op::Call { callee: Callee::Sym(s), sig: Box::new(sig), args: [x].into(), pad: 0 }, I::I64);
        let h = self.emit(Op::Hi(r), I::I64);
        let k = |s: &mut Self, v: f64| match s.float(v, f) {
            Val::One(v) => v,
            _ => unreachable!(),
        };
        let (low, high) = if signed { (k(self, -(2f64.powi(127))), k(self, 2f64.powi(127))) } else { (k(self, 0.0), k(self, 2f64.powi(128))) };
        let (under, over, nan) = (self.cmp(Cmp::FLt, x, low), self.cmp(Cmp::FGe, x, high), self.cmp(Cmp::FNe, x, x));
        let (zero, ones) = (self.word(0), self.word(u64::MAX));
        let (min, max) = if signed { (self.word(1 << 63), self.word(u64::MAX >> 1)) } else { (zero, ones) };
        let part = |s: &mut Self, v: V, min: V, max: V| {
            let v = s.select(under, min, v);
            let v = s.select(over, max, v);
            s.select(nan, zero, v)
        };
        Val::Two(part(self, r, zero, ones), part(self, h, min, max))
    }

    // Coercions.

    pub fn coerce(&mut self, v: Val, from: Ty, to: Ty, dst: Option<V>) -> Val {
        if from == to {
            return v;
        }
        match (self.kind(from), self.kind(to)) {
            (Kind::FnDef(d, args), Kind::FnPtr(..)) => match self.l.pointer_sym(d, args) {
                Some(s) => Val::One(self.emit(Op::SymAddr(s), I::I64)),
                None => v,
            },
            (Kind::Closure(..), Kind::FnPtr(..)) => Val::One(self.sym(Item::ClosurePtr(from))),
            (Kind::Ref(..) | Kind::Ptr(..), Kind::Ref(..) | Kind::Ptr(..)) => {
                let (a, b) = (self.l.pointee(from), self.l.pointee(to));
                match v {
                    Val::One(p) if !self.layout(b).sized => {
                        let m = self.unsize_meta(a, b, None);
                        Val::Two(p, m)
                    }
                    Val::Two(p, m) => {
                        let m = self.unsize_meta(a, b, Some(m));
                        Val::Two(p, m)
                    }
                    v => v,
                }
            }
            (Kind::Adt(..), Kind::Adt(..)) | (Kind::Tuple(_), Kind::Tuple(_)) => {
                if self.layout(from).fields.len() < self.field_types(from).len() {
                    let what = format!("a coercion of {} to {}", self.l.c.show(from), self.l.c.show(to));
                    self.problem(&what);
                    return v;
                }
                let p = self.in_memory(v, from);
                let src = self.at_addr(p, from);
                let out = match dst {
                    Some(p) => p,
                    None => self.temp(to),
                };
                let q = self.at_addr(out, to);
                for k in 0..self.field_types(from).len() as u32 {
                    let (x, y) = (self.field(&src, k), self.field(&q, k));
                    let v = self.load_val(x.addr, x.ty);
                    let v = self.coerce(v, x.ty, y.ty, Some(y.addr));
                    if !matches!(v, Val::Mem(a) if a == y.addr) {
                        self.store_val(y.addr, v, y.ty);
                    }
                }
                self.load_val(out, to)
            }
            (Kind::Pat(a, _), Kind::Pat(b, _)) => self.coerce(v, a, b, dst),
            _ => v,
        }
    }
    /// What goes with a pointer after its target becomes a slice or trait object.
    fn unsize_meta(&mut self, from: Ty, to: Ty, old: Option<V>) -> V {
        if from == to
            && let Some(m) = old
        {
            return m;
        }
        match (self.kind(from), self.kind(to)) {
            (Kind::Array(_, n), Kind::Slice(_)) if old.is_none() => {
                let Kind::Const(n) = self.kind(n) else {
                    let text = format!("a coercion from {} (length {:?})", self.l.c.show(from), self.kind(n));
                    self.problem(&text);
                    return self.word(0);
                };
                self.word(n)
            }
            (Kind::Dyn(..), Kind::Dyn(..)) => {
                let m = old.unwrap();
                match self.l.super_slot(from, to) {
                    Some(k) => {
                        let q = self.offset(m, k as u64 * 8);
                        self.load(q, I::I64)
                    }
                    None => m,
                }
            }
            (_, Kind::Dyn(..)) if old.is_none() => self.sym(Item::Table(from, to)),
            _ => {
                if let Some(m) = old
                    && self.l.tail(from) == self.l.tail(to)
                {
                    return m;
                }
                let (a, b) = (self.field_types(from), self.field_types(to));
                match (a.last(), b.last()) {
                    (Some(&a), Some(&b)) => self.unsize_meta(a, b, old),
                    _ => match old {
                        Some(m) => m,
                        None => {
                            self.problem("a coercion");
                            self.word(0)
                        }
                    },
                }
            }
        }
    }
    /// The size and alignment of what a pointer points to.
    pub fn size_of(&mut self, t: Ty, meta: Option<V>) -> (V, V) {
        let l = self.layout(t);
        if l.sized {
            return (self.word(l.size), self.word(l.align as u64));
        }
        match (self.kind(t), meta) {
            (Kind::Prim(2), Some(m)) => (m, self.word(1)),
            (Kind::Slice(x), Some(m)) => {
                let n = self.layout(x).size;
                let n = self.word(n);
                (self.bin(Bin::Mul, m, n), self.word(l.align as u64))
            }
            (Kind::Dyn(..), Some(m)) => {
                let (p, q) = (self.offset(m, 8), self.offset(m, 16));
                (self.load(p, I::I64), self.load(q, I::I64))
            }
            (Kind::Adt(..) | Kind::Tuple(_), Some(_)) => {
                let last = *self.field_types(t).last().unwrap();
                let (size, align) = self.size_of(last, meta);
                let align = self.at_most_packed(t, align);
                let zero = self.word(0);
                let p = Place { addr: zero, meta, ty: t, path: None };
                let k = self.field_types(t).len() as u32 - 1;
                let start = self.field(&p, k).addr;
                let own = self.word(l.align as u64);
                let more = self.cmp(Cmp::Ugt, align, own);
                let align = self.select(more, align, own);
                let end = self.bin(Bin::Add, start, size);
                let one = self.word(1);
                let less = self.bin(Bin::Sub, align, one);
                let end = self.bin(Bin::Add, end, less);
                let mask = self.bin(Bin::Sub, zero, align);
                (self.bin(Bin::And, end, mask), align)
            }
            _ => (self.word(0), self.word(1)),
        }
    }

    // Other expressions.

    pub fn format(&mut self, template: &std::rc::Rc<[u8]>, args: &[Id], uses: &[(u32, Show)], t: Ty, to: Option<V>) -> Val {
        let out = match to {
            Some(p) => p,
            None => self.temp(t),
        };
        let q = self.at_addr(out, t);
        let (a, b) = (self.field(&q, 0), self.field(&q, 1));
        let text = self.sym(Item::Bytes(template.clone()));
        self.store(a.addr, text);
        if uses.is_empty() {
            let n = self.word((template.len() as u64) << 1 | 1);
            self.store(b.addr, n);
            return self.load_val(out, t);
        }
        let extend = self.extend.take();
        let mut place = |x: Id| {
            self.extend = extend;
            self.place(x)
        };
        let places: Vec<Place> = args.iter().map(|&x| place(x)).collect();
        let one = self.l.c.t.make(Kind::Adt(self.l.c.lang.format_argument, EMPTY));
        let l = self.layout(one);
        let list = self.alloca(l.size * uses.len() as u64, l.align);
        for (k, &(i, show)) in uses.iter().enumerate() {
            let p = &places[i as usize];
            let name = match show {
                Show::Display => "new_display",
                Show::Debug => "new_debug",
                Show::Octal => "new_octal",
                Show::LowerHex => "new_lower_hex",
                Show::UpperHex => "new_upper_hex",
                Show::Pointer => "new_pointer",
                Show::Binary => "new_binary",
                Show::LowerExp => "new_lower_exp",
                Show::UpperExp => "new_upper_exp",
                Show::Usize => "from_usize",
            };
            let f = self.l.inherent(self.l.c.lang.format_argument, name);
            let args = if show == Show::Usize { EMPTY } else { self.l.c.t.list(&[p.ty]) };
            // A value without a size gets one more reference around it.
            let (mut v, mut args) = (self.pointer(p), args);
            if show != Show::Usize && !self.layout(p.ty).sized {
                let r = self.l.c.t.make(Kind::Ref(false, p.ty));
                let q = self.temp(r);
                self.store_val(q, v, r);
                v = Val::One(q);
                args = self.l.c.t.list(&[r]);
            }
            let to = self.offset(list, k as u64 * l.size);
            let v = self.call_fn(f, args, vec![(v, ERROR)], one, Some(to));
            if !matches!(v, Val::Mem(_)) {
                self.store_val(to, v, one);
            }
        }
        self.store(b.addr, list);
        self.load_val(out, t)
    }

    /// Calls something that follows the C rules.
    pub fn call_foreign(&mut self, callee: Callee, vals: Vec<(Val, Ty)>, t: Ty, to: Option<V>) -> Val {
        let mut sig = Sig::default();
        let mut args = vec![];
        let ret = self.layout(t);
        let mut parts = None;
        let mut out = None;
        match ret.abi {
            Abi::None => {}
            Abi::One(i) if !self.is_record(t) => sig.rets.push(i),
            Abi::Two(a, b, _) if !self.is_record(t) => sig.rets.extend([a, b]),
            _ => {
                let p = match to {
                    Some(p) => p,
                    None => self.temp(t),
                };
                out = Some(p);
                match self.classes(t) {
                    Some(c) => {
                        sig.rets.extend(&c);
                        parts = Some(c);
                    }
                    None => {
                        sig.params.push(Param::Val(I::I64));
                        args.push(p);
                    }
                }
            }
        }
        for (v, t) in vals {
            // In C it is an array, of which a function gets the address.
            if self.is_list(t) {
                let p = self.in_memory(v, t);
                sig.params.push(Param::Val(I::I64));
                args.push(p);
                continue;
            }
            if t != ERROR && self.is_record(t) && !matches!(v, Val::None) {
                let l = self.layout(t);
                match self.classes(t).filter(|c| fit(&sig.params, c)) {
                    Some(c) => {
                        let p = self.alloca(16, 16);
                        self.store_val(p, v, t);
                        for (k, i) in c.into_iter().enumerate() {
                            let q = self.offset(p, k as u64 * 8);
                            let x = self.load(q, i);
                            sig.params.push(Param::Val(i));
                            args.push(x);
                        }
                    }
                    None => {
                        let p = self.in_memory(v, t);
                        sig.params.push(Param::ByVal { size: l.size as u32, align: l.align.max(8) });
                        args.push(p);
                    }
                }
                continue;
            }
            match v {
                Val::None => {}
                Val::One(x) => {
                    // The other side may read 32 bits.
                    let i = self.f.ty(x);
                    let x = if !i.is_float() && i.size() < 4 { self.resize(x, I::I32, self.is_signed(t)) } else { x };
                    sig.params.push(Param::Val(self.f.ty(x)));
                    args.push(x);
                }
                Val::Two(x, y) => {
                    let wide = matches!(self.kind(t), Kind::Prim(7 | 13));
                    sig.params.extend(if wide { [Param::Lo128, Param::Hi128] } else { [Param::Val(self.f.ty(x)), Param::Val(self.f.ty(y))] });
                    args.extend([x, y]);
                }
                Val::Mem(p) => {
                    sig.params.push(Param::Val(I::I64));
                    args.push(p);
                }
            }
        }
        let (first, two) = (sig.rets.first().copied(), sig.rets.get(1).copied());
        let op = Op::Call { callee, sig: Box::new(sig), args: args.into(), pad: 0 };
        self.note(&op);
        let r = self.f.push(self.at, op, first);
        if ret.never {
            self.stop();
            return self.anything(t);
        }
        if let Some(p) = out {
            if parts.is_some() {
                // The registers may have more bytes than the value.
                let q = self.alloca(16, 16);
                self.store(q, r);
                if let Some(b) = two {
                    let h = self.emit(Op::Hi(r), b);
                    let q = self.offset(q, 8);
                    self.store(q, h);
                }
                self.copy(p, q, ret.size);
            }
            return self.load_val(p, t);
        }
        match (first, two) {
            (Some(_), Some(b)) => Val::Two(r, self.emit(Op::Hi(r), b)),
            (Some(_), None) => Val::One(r),
            _ => Val::None,
        }
    }
    /// The body of `Item::ForC`.
    pub fn for_c(&mut self, d: u32, args: List) {
        let (params, ret) = (self.l.params(d, args), self.l.result(d, args));
        let mut sig = Sig::default();
        let l = self.layout(ret);
        let back = if l.size > 0 && self.is_record(ret) { Some(self.classes(ret)) } else { None };
        match (&back, l.abi) {
            (Some(Some(c)), _) => sig.rets.extend(c),
            (Some(None), _) => {
                sig.params.push(Param::Val(I::I64));
                sig.rets.push(I::I64);
            }
            (None, Abi::One(i)) => sig.rets.push(i),
            (None, Abi::Two(a, b, _)) => sig.rets.extend([a, b]),
            _ => {}
        }
        if self.l.takes_list(d) {
            return self.with_list(d, args, sig, back);
        }
        // First the signature, then what it stands for.
        let mut kinds = vec![];
        for &t in &params {
            let l = self.layout(t);
            let from = sig.params.len() as u32;
            if self.is_list(t) {
                sig.params.push(Param::Val(I::I64));
                kinds.push((from, Some(None)));
                continue;
            }
            if l.size > 0 && self.is_record(t) {
                let c = self.classes(t).filter(|c| fit(&sig.params, c));
                match &c {
                    Some(c) => sig.params.extend(c.iter().map(|&i| Param::Val(i))),
                    None => sig.params.push(Param::ByVal { size: l.size as u32, align: l.align.max(8) }),
                }
                kinds.push((from, Some(c)));
                continue;
            }
            match l.abi {
                Abi::None => {}
                Abi::One(i) => sig.params.push(Param::Val(i)),
                Abi::Two(..) if matches!(self.kind(t), Kind::Prim(7 | 13)) => sig.params.extend([Param::Lo128, Param::Hi128]),
                Abi::Two(a, b, _) => sig.params.extend([Param::Val(a), Param::Val(b)]),
                Abi::Memory => sig.params.push(Param::Val(I::I64)),
            }
            kinds.push((from, None));
        }
        self.f.sig = sig;
        let out = matches!(back, Some(None)).then(|| self.param(0));
        let mut vals = vec![];
        for (&t, (from, record)) in params.iter().zip(kinds) {
            let v = match record {
                None => self.take_val(t, &mut from.clone()),
                Some(None) => {
                    let p = self.param(from);
                    self.load_val(p, t)
                }
                Some(Some(c)) => {
                    let p = self.alloca(16, 16);
                    for k in 0..c.len() as u32 {
                        let (x, q) = (self.param(from + k), self.offset(p, k as u64 * 8));
                        self.store(q, x);
                    }
                    self.load_val(p, t)
                }
            };
            vals.push((v, t));
        }
        let v = self.call_fn(d, args, vals, ret, out);
        self.return_to_c(v, ret, back, out);
    }
    fn return_to_c(&mut self, v: Val, ret: Ty, back: Option<Option<Vec<I>>>, out: Option<V>) {
        if self.is_dead() {
            return;
        }
        let rets = match (back, v) {
            (Some(None), v) => {
                let p = out.unwrap();
                if !matches!(v, Val::Mem(q) if q == p) {
                    self.store_val(p, v, ret);
                }
                vec![p]
            }
            (Some(Some(c)), v) => {
                let p = self.alloca(16, 16);
                self.store_val(p, v, ret);
                c.iter()
                    .enumerate()
                    .map(|(k, &i)| {
                        let q = self.offset(p, k as u64 * 8);
                        self.load(q, i)
                    })
                    .collect()
            }
            (_, Val::One(x)) => vec![x],
            (_, Val::Two(x, y)) => vec![x, y],
            _ => vec![],
        };
        self.effect(Op::Ret(rets.into()));
    }
    /// The body of `Item::ForC` for a function with `mut ap: ...`. It takes everything that registers can hold,
    /// writes it down where a `va_list` of C has it, and gets its own parameters from there, too.
    fn with_list(&mut self, d: u32, args: List, mut sig: Sig, back: Option<Option<Vec<I>>>) {
        sig.params = vec![Param::Val(I::I64); 6];
        sig.params.extend([Param::Val(I::F64); 8]);
        // The first of those on the stack.
        sig.params.push(Param::ByVal { size: 8, align: 8 });
        self.f.sig = sig;
        self.f.inline = ftl_ir::Inline::Never;
        let saved = self.alloca(176, 16);
        for k in 0..14 {
            let v = self.param(k);
            let p = self.offset(saved, if k < 6 { k as u64 * 8 } else { 48 + (k as u64 - 6) * 16 });
            self.store(p, v);
        }
        let more = self.param(14);
        let list = self.alloca(24, 8);
        let (ints, floats) = (self.int(I::I32, 0), self.int(I::I32, 48));
        for (at, v) in [(0, ints), (4, floats), (8, more), (16, saved)] {
            let p = self.offset(list, at);
            self.store(p, v);
        }
        let out = matches!(back, Some(None)).then(|| {
            let p = self.next_argument(list, &[I::I64], 8, 8);
            self.load(p, I::I64)
        });
        let mut vals = vec![];
        for t in self.l.params(d, args) {
            let l = self.layout(t);
            let v = if self.is_list(t) {
                Val::Mem(list)
            } else if l.size == 0 {
                Val::None
            } else {
                let classes = if self.is_record(t) {
                    self.classes(t).unwrap_or_default()
                } else {
                    match l.abi {
                        Abi::One(i) => vec![if i.is_float() { I::F64 } else { I::I64 }],
                        _ => vec![I::I64; 2],
                    }
                };
                let p = self.next_argument(list, &classes, l.size, l.align);
                self.load_val(p, t)
            };
            vals.push((v, t));
        }
        let ret = self.l.result(d, args);
        let Some(s) = self.l.function_sym(d, args) else { return };
        let v = self.call_value(Callee::Sym(s), vals, ret, out, false);
        self.return_to_c(v, ret, back, out);
    }
    /// Where the next argument in a `va_list` is, which goes on to the one after it. There are no classes for
    /// what is always on the stack.
    pub fn next_argument(&mut self, list: V, classes: &[I], size: u64, align: u32) -> V {
        let at = [0, 4, 8, 16].map(|n| self.offset(list, n));
        let mut more = self.load(at[2], I::I64);
        if align > 8 {
            let (n, mask) = (self.word(15), self.word(!15));
            let up = self.bin(Bin::Add, more, n);
            more = self.bin(Bin::And, up, mask);
        }
        let after = self.offset(more, size.next_multiple_of(8));
        if classes.is_empty() {
            self.store(at[2], after);
            return more;
        }
        let saved = self.load(at[3], I::I64);
        let used = [self.load(at[0], I::I32), self.load(at[1], I::I32)];
        let floats = classes.iter().filter(|c| c.is_float()).count() as u64;
        let needs = [(classes.len() as u64 - floats) * 8, floats * 16];
        // All of it is in registers, or nothing.
        let mut fits = None;
        for (k, end) in [48, 176].into_iter().enumerate().filter(|&(k, _)| needs[k] > 0) {
            let last = self.int(I::I32, end - needs[k]);
            let x = self.cmp(Cmp::Ule, used[k], last);
            fits = Some(fits.map_or(x, |y| self.bin(Bin::And, x, y)));
        }
        let fits = fits.unwrap();
        let mut next = [0, 1].map(|k| {
            let n = self.resize(used[k], I::I64, false);
            self.bin(Bin::Add, saved, n)
        });
        let parts: Vec<V> = classes
            .iter()
            .enumerate()
            .map(|(k, c)| {
                let own = next[c.is_float() as usize];
                next[c.is_float() as usize] = self.offset(own, if c.is_float() { 16 } else { 8 });
                let other = self.offset(more, k as u64 * 8);
                self.select(fits, own, other)
            })
            .collect();
        for k in 0..2 {
            if needs[k] > 0 {
                let n = self.int(I::I32, needs[k]);
                let n = self.bin(Bin::Add, used[k], n);
                let n = self.select(fits, n, used[k]);
                self.store(at[k], n);
            }
        }
        let more = self.select(fits, more, after);
        self.store(at[2], more);
        if let [p] = parts[..] {
            return p;
        }
        let whole = self.alloca(16, 16);
        for (k, (p, &c)) in parts.into_iter().zip(classes).enumerate() {
            let (x, q) = (self.load(p, c), self.offset(whole, k as u64 * 8));
            self.store(q, x);
        }
        whole
    }
    fn is_list(&mut self, t: Ty) -> bool {
        matches!(self.kind(t), Kind::Adt(d, _) if d != 0 && d == self.l.c.lang.va_list)
    }
    /// Whether C passes a type as a struct.
    fn is_record(&mut self, t: Ty) -> bool {
        self.l.is_record(t)
    }
    /// The registers for a struct; none if it goes through memory.
    fn classes(&mut self, t: Ty) -> Option<Vec<I>> {
        let l = self.layout(t);
        if l.size > 16 || l.size == 0 {
            return None;
        }
        let mut leaves = vec![];
        self.leaves(t, 0, &mut leaves);
        let n = l.size.div_ceil(8);
        Some(
            (0..n)
                .map(|k| {
                    let mut floats = leaves.iter().filter(|x| x.0 / 8 == k);
                    if floats.clone().all(|x| x.1.is_float()) && floats.next().is_some() { I::F64 } else { I::I64 }
                })
                .collect(),
        )
    }
    fn leaves(&mut self, t: Ty, at: u64, out: &mut Vec<(u64, I)>) {
        let l = self.layout(t);
        match (self.kind(t), l.abi) {
            (Kind::Prim(_), Abi::One(i)) => out.push((at, i)),
            (Kind::Array(x, n), _) => {
                let size = self.layout(x).size;
                if let Kind::Const(n) = self.kind(n) {
                    (0..n.min(16)).for_each(|k| self.leaves(x, at + k * size, out));
                }
            }
            (Kind::Adt(d, _), _) if self.l.c.r.defs[d as usize].kind != K::Enum => {
                for (k, f) in self.field_types(t).into_iter().enumerate() {
                    self.leaves(f, at + l.fields[k], out);
                }
            }
            // The tag, and the fields of all variants.
            (Kind::Adt(d, args), Abi::Two(..) | Abi::Memory) if let Tag::At(tag, ..) = l.tag => {
                out.push((at + tag, I::I64));
                for (k, v) in self.l.variants(d).into_iter().enumerate() {
                    for (n, f) in self.l.field_types(v, args).into_iter().enumerate() {
                        self.leaves(f, at + l.variants[k][n], out);
                    }
                }
            }
            (Kind::Tuple(_), _) => {
                for (k, f) in self.field_types(t).into_iter().enumerate() {
                    self.leaves(f, at + l.fields[k], out);
                }
            }
            _ => out.extend((0..l.size.div_ceil(8)).map(|k| (at + k * 8, I::I64))),
        }
    }
}

/// Whether C passes a struct in registers after these parameters: only if there are enough for all of it.
fn fit(before: &[Param], classes: &[I]) -> bool {
    let (mut ints, mut floats) = (0, 0);
    for p in before {
        match p {
            Param::Val(i) if i.is_float() => floats += 1,
            Param::Val(_) => ints += 1,
            Param::Lo128 if ints < 5 => ints += 2,
            _ => {}
        }
    }
    let own = classes.iter().filter(|c| c.is_float()).count();
    (own == 0 || floats + own <= 8) && (own == classes.len() || ints + classes.len() - own <= 6)
}
fn int_op(op: K, signed: bool) -> Bin {
    match op {
        K::Add => Bin::Add,
        K::Sub => Bin::Sub,
        K::Mul => Bin::Mul,
        K::Div if signed => Bin::SDiv,
        K::Div => Bin::UDiv,
        K::Rem if signed => Bin::SRem,
        K::Rem => Bin::URem,
        K::BitAnd => Bin::And,
        K::BitOr => Bin::Or,
        K::BitXor => Bin::Xor,
        K::Shl => Bin::Shl,
        _ if signed => Bin::Sar,
        _ => Bin::Shr,
    }
}

impl Low<'_> {
    /// The function that a pointer to `d` points to.
    pub fn pointer_sym(&mut self, d: u32, args: List) -> Option<ftl_ir::Sym> {
        // Two that are both tracked tell apart where they are declared.
        let d = self.defined(d).filter(|&f| !(self.is_tracked(d) && self.is_tracked(f))).unwrap_or(d);
        let (p, r) = (self.params(d, args), self.result(d, args));
        if self.takes_list(d) {
            return match self.target(d, args) {
                crate::Target::Fn(d, l) => Some(self.sym(Item::ForC(d, l))),
                _ => None,
            };
        }
        let is_other = |l: &mut Self, t: Ty| l.layout(t).size > 0 && (l.is_record(t) || matches!(l.c.t.kind(t), Kind::Prim(7 | 13)));
        if !self.is_foreign(d) && self.c.follows_c(d) && p.into_iter().chain([r]).any(|t| is_other(self, t)) {
            return Some(self.sym(Item::ForC(d, args)));
        }
        self.function_sym(d, args)
    }
    /// Whether C passes it as a `struct`.
    fn is_record(&mut self, t: Ty) -> bool {
        match self.c.t.kind(t) {
            Kind::Adt(d, args) => {
                let r = self.repr(d);
                if r.transparent {
                    let fields = self.field_types(d, args);
                    return fields.into_iter().any(|t| self.layout(t).size > 0 && self.is_record(t));
                }
                // `Option<&T>` and enums without fields are plain values.
                self.c.r.defs[d as usize].kind != K::Enum || !matches!(self.layout(t).abi, Abi::One(_))
            }
            Kind::Tuple(_) | Kind::Array(..) => true,
            _ => false,
        }
    }
}
