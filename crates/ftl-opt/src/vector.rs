//! Loops over arrays with 16 bytes at a time: a small part of what FTLC's `ir/vectorize.cpp` does.
//!
//! A loop of one block that only loads, computes and stores elements one after the other gets a copy
//! that handles whole registers. The old loop stays behind it for the rest, of which there is
//! always some, so that all that comes after sees the values of the old loop.

use crate::cfg::last;
use crate::loops::{Loop, Shape, entries, front};
use crate::util::Map;
use ftl_ir::*;

const MAX_BODY: usize = 40;
/// Pairs of arrays that are tested for overlap before the loop.
const MAX_CHECKS: usize = 6;

/// `base + phi * scale + off`
#[derive(Clone, Copy, PartialEq)]
pub struct Place {
    pub base: Option<Value>,
    pub phi: Value,
    pub scale: i64,
    pub off: i64,
}

#[derive(Clone, Copy)]
struct Access {
    at: Place,
    store: bool,
}

struct Plan {
    head: u32,
    pre: u32,
    /// Phis that go up by a constant, with where they start.
    steps: Vec<(Value, Value, i64)>,
    /// Phi, start, operation, and what is added each time.
    sums: Vec<(Value, Value, Bin, Value, Value)>,
    /// The one that ends the loop: phi, start, step, the bound, and whether it is `next < bound`.
    end: (Value, Value, i64, Value, bool),
    accesses: Vec<Access>,
    /// The type of all elements, and how many registers are handled at once.
    ty: Ty,
    times: usize,
}

fn constant(f: &Function, v: Value) -> Option<i64> {
    if let Op::Const(k) = f.inst(v).op { Some(crate::util::signed(f.ty(v), k)) } else { None }
}

pub struct Body<'a> {
    pub f: &'a Function,
    /// Values made in the loop.
    pub own: &'a [bool],
    pub steps: &'a [(Value, Value, i64)],
}

impl Body<'_> {
    pub fn fixed(&self, v: Value) -> bool {
        !self.own[v.idx()] || matches!(self.f.inst(v).op, Op::Const(_) | Op::SymAddr(_))
    }
    pub fn place(&self, v: Value) -> Option<Place> {
        let f = self.f;
        if self.steps.iter().any(|s| s.0 == v) {
            return Some(Place { base: None, phi: v, scale: 1, off: 0 });
        }
        match f.inst(v).op {
            Op::Bin(Bin::Add, a, b) => {
                if let Some(k) = constant(f, b) {
                    let p = self.place(a)?;
                    return Some(Place { off: p.off.checked_add(k)?, ..p });
                }
                let (inv, x) = if self.fixed(a) { (a, b) } else { (b, a) };
                let p = self.place(x)?;
                (self.fixed(inv) && p.base.is_none()).then_some(Place { base: Some(inv), ..p })
            }
            Op::Bin(op @ (Bin::Shl | Bin::Mul), a, b) => {
                let k = constant(f, b)?;
                let k = if op == Bin::Shl { 1i64.checked_shl(u32::try_from(k).ok()?)? } else { k };
                let p = self.place(a)?;
                p.base.is_none().then_some(())?;
                Some(Place { scale: p.scale.checked_mul(k)?, off: p.off.checked_mul(k)?, ..p })
            }
            _ => None,
        }
    }
}

/// Phis of a loop of one block that go up or down by a constant, with where they start.
pub fn steps(f: &Function, list: &[Value], head: u32, pre: u32) -> Vec<(Value, Value, i64)> {
    let mut steps = vec![];
    for &p in list {
        let Op::Phi(inputs) = &f.inst(p).op else { break };
        let of = |b: u32| inputs.iter().find(|i| i.0.0 == b).map(|i| i.1);
        if f.ty(p) == Ty::I64
            && let (Some(start), Some(next)) = (of(pre), of(head))
            && let Op::Bin(Bin::Add, a, k) = f.inst(next).op
            && a == p
            && let Some(k) = constant(f, k)
        {
            steps.push((p, start, k));
        }
    }
    steps
}
/// What ends a loop of one block: phi, start, step, the bound, and whether it goes on while
/// `next < bound` or while `next != bound`.
pub fn ending(f: &Function, b: &Body, head: u32) -> Option<(Value, Value, i64, Value, bool)> {
    let Op::CondBr { cond, t, f: e } = *last(f, head) else { return None };
    if (t.0 == head) == (e.0 == head) || !b.own[cond.idx()] {
        return None;
    }
    // The test at the end, written as `next op bound` for going on.
    let Op::Cmp(mut op, mut x, mut y) = f.inst(cond).op else { return None };
    if f.ty(x) != Ty::I64 {
        return None;
    }
    if b.fixed(x) {
        (op, x, y) = (
            match op {
                Cmp::Eq | Cmp::Ne => op,
                Cmp::Ult => Cmp::Ugt,
                Cmp::Ugt => Cmp::Ult,
                Cmp::Ule => Cmp::Uge,
                Cmp::Uge => Cmp::Ule,
                _ => return None,
            },
            y,
            x,
        );
    }
    let less = match (op, t.0 == head) {
        (Cmp::Ne, true) | (Cmp::Eq, false) => false,
        (Cmp::Ult, true) | (Cmp::Uge, false) => true,
        _ => return None,
    };
    let Op::Bin(Bin::Add, p, k) = f.inst(x).op else { return None };
    let &(phi, start, step) = b.steps.iter().find(|s| s.0 == p)?;
    if constant(f, k) != Some(step) || !b.fixed(y) || step <= 0 || !(step as u64).is_power_of_two() || less && step != 1 {
        return None;
    }
    Some((phi, start, step, y, less))
}

fn plan(f: &Function, s: &Shape, l: &Loop) -> Option<Plan> {
    let [head] = l.blocks[..] else { return None };
    let pre = front(s, l)?;
    let list = &f.blocks[head as usize];
    // Notes are no work.
    if list.iter().filter(|v| !matches!(f.inst(**v).op, Op::NonZero(_))).count() > MAX_BODY {
        return None;
    }
    let mut own = vec![false; f.insts.len()];
    list.iter().for_each(|v| own[v.idx()] = true);
    let mut uses: Map<u32, u32> = Map::default();
    for &v in list {
        f.inst(v).op.for_each_operand(|x| *uses.entry(x.0).or_default() += 1);
    }
    let (mut steps, mut sums) = (vec![], vec![]);
    for &p in list {
        let Op::Phi(inputs) = &f.inst(p).op else { break };
        let of = |b: u32| inputs.iter().find(|i| i.0.0 == b).map(|i| i.1);
        let (start, next) = (of(pre)?, of(head)?);
        let Op::Bin(op, a, b) = f.inst(next).op else { return None };
        if !own[next.idx()] {
            return None;
        }
        if op == Bin::Add
            && a == p
            && f.ty(p) == Ty::I64
            && let Some(k) = constant(f, b)
        {
            steps.push((p, start, k));
            continue;
        }
        let x = if a == p { b } else { a };
        let once = uses.get(&p.0) == Some(&1) && uses.get(&next.0) == Some(&1);
        if !once || (a != p && b != p) || !matches!(op, Bin::Add | Bin::Xor | Bin::And | Bin::Or) || f.ty(p).is_float() || f.ty(p).is_wide() {
            return None;
        }
        sums.push((p, start, op, x, next));
    }
    let b = Body { f, own: &own, steps: &steps };
    let Op::CondBr { cond, .. } = *last(f, head) else { return None };
    if uses.get(&cond.0) != Some(&1) {
        return None;
    }
    let end = ending(f, &b, head)?;
    // Everything else: memory, then what is computed with it.
    let mut ty = None;
    let mut accesses = vec![];
    let mut data = vec![false; f.insts.len()];
    let mut same = |t: Ty| *ty.get_or_insert(t) == t;
    let nexts: Vec<Value> =
        list.iter().filter_map(|&v| if let Op::Phi(i) = &f.inst(v).op { i.iter().find(|i| i.0.0 == head).map(|i| i.1) } else { None }).collect();
    let access = |ptr: Value, t: Ty, store: bool| {
        let at = b.place(ptr)?;
        let step = steps.iter().find(|s| s.0 == at.phi)?.2;
        (at.scale.checked_mul(step)? == t.size() as i64 && !t.is_wide()).then_some(Access { at, store })
    };
    let mut n = 0;
    for &v in &list[..list.len() - 1] {
        let known = |x: Value| data[x.idx()] || b.fixed(x);
        match f.inst(v).op {
            Op::Phi(_) | Op::Const(_) | Op::SymAddr(_) | Op::NonZero(_) => {}
            _ if v == cond => {}
            Op::Load(p) => {
                let t = f.ty(v);
                accesses.push(access(p, t, false)?);
                if !same(t) {
                    return None;
                }
                data[v.idx()] = true;
                n += 1;
            }
            Op::Store { ptr, val } => {
                let t = f.ty(val);
                accesses.push(access(ptr, t, true)?);
                if !same(t) || !known(val) {
                    return None;
                }
                n += 1;
            }
            Op::Bin(op, x, y) => {
                if sums.iter().any(|s| s.4 == v) {
                    let x = sums.iter().find(|s| s.4 == v).unwrap().3;
                    if !data[x.idx()] || !same(f.ty(v)) {
                        return None;
                    }
                    n += 1;
                } else if data[x.idx()] || data[y.idx()] {
                    let t = f.ty(v);
                    let tests = matches!(op, Bin::And | Bin::Or | Bin::Xor) && is_test(f, &data, x) && is_test(f, &data, y);
                    let good = match op {
                        _ if tests => true,
                        Bin::FAdd | Bin::FSub | Bin::FMul | Bin::FDiv => true,
                        _ if t.is_float() => false,
                        Bin::Add | Bin::Sub | Bin::And | Bin::Or | Bin::Xor => true,
                        Bin::Mul => matches!(t, Ty::I16 | Ty::I32),
                        Bin::Shl | Bin::Shr => constant(f, y).is_some_and(|k| (0..t.bits() as i64).contains(&k)),
                        Bin::Sar => t != Ty::I8 && t != Ty::I64 && constant(f, y).is_some_and(|k| (0..t.bits() as i64).contains(&k)),
                        _ => false,
                    };
                    if !good || !known(x) || !known(y) || !tests && !same(t) {
                        return None;
                    }
                    data[v.idx()] = true;
                    n += 1;
                }
                // Counters and addresses, or something that stays the same.
                else if !nexts.contains(&v) && b.place(v).is_none() && !(b.fixed(x) && b.fixed(y)) {
                    return None;
                }
            }
            Op::Cmp(op, x, y) if known(x) && known(y) && !op.is_float() => {
                let t = f.ty(x);
                if !same(t) || t == Ty::I64 {
                    return None;
                }
                data[v.idx()] = true;
                n += 2;
            }
            // The number 0 or 1 of a test, where the elements are bytes.
            Op::Select { cond, t: x, f: y } if is_test(f, &data, cond) && known(x) && known(y) => {
                if !same(f.ty(v)) {
                    return None;
                }
                data[v.idx()] = true;
                n += 3;
            }
            Op::Conv(Conv::ZExt, x) if is_test(f, &data, x) && same(f.ty(v)) => {
                data[v.idx()] = true;
                n += 1;
            }
            _ => return None,
        }
    }
    // Only counters are used as addresses; data in them was refused by `place`.
    let ty = ty?;
    if accesses.is_empty() || ty.is_wide() {
        return None;
    }
    let times = if n <= 5 {
        4
    } else if n <= 10 {
        2
    } else {
        1
    };
    // What is stored must be apart from all else, or the same elements.
    for a in accesses.iter().filter(|a| a.store) {
        for o in &accesses {
            let step = |p: Value| steps.iter().find(|s| s.0 == p).unwrap();
            if a.at != o.at && a.at.base == o.at.base && step(a.at.phi).1 == step(o.at.phi).1 {
                return None;
            }
        }
    }
    Some(Plan { head, pre, steps, sums, end, accesses, ty, times })
}

/// Whether a value is a test of the elements: 0 or 1, for which registers have no or all bits.
fn is_test(f: &Function, data: &[bool], v: Value) -> bool {
    match f.inst(v).op {
        _ if !data[v.idx()] => false,
        Op::Cmp(..) => true,
        Op::Bin(Bin::And | Bin::Or | Bin::Xor, x, y) => is_test(f, data, x) && is_test(f, data, y),
        _ => false,
    }
}

const P: u8 = 0x66;
const fn op(o: u8) -> VecOp {
    VecOp::new(P, 1, o)
}
fn shift(o: u8, ext: u8, by: u8) -> VecOp {
    VecOp { ext: Some(ext), ..op(o).imm(by) }
}
/// 0 to 3 for elements of 1 to 8 bytes.
fn width(t: Ty) -> u8 {
    t.size().trailing_zeros() as u8
}

struct Out<'a> {
    f: &'a mut Function,
    at: Block,
}

impl Out<'_> {
    fn put(&mut self, o: Op, ty: Ty) -> Value {
        self.f.push(self.at, o, Some(ty))
    }
    fn int(&mut self, k: i64) -> Value {
        self.put(Op::Const(k as u64), Ty::I64)
    }
    fn bin(&mut self, o: Bin, a: Value, b: Value) -> Value {
        let ty = self.f.ty(a);
        self.put(Op::Bin(o, a, b), ty)
    }
    fn plus(&mut self, a: Value, k: i64) -> Value {
        if k == 0 {
            return a;
        }
        let k = self.int(k);
        self.bin(Bin::Add, a, k)
    }
    fn vec(&mut self, code: VecOp, a: Value, b: Option<Value>) -> Value {
        self.put(Op::Vec { code, a, b }, Ty::V128)
    }
    fn zero(&mut self) -> Value {
        self.put(Op::Const(0), Ty::V128)
    }
    /// One value in all elements.
    fn splat(&mut self, x: Value) -> Value {
        let ty = self.f.ty(x);
        if self.f.inst(x).op == Op::Const(0) {
            return self.zero();
        }
        let x = match ty {
            Ty::F32 => self.put(Op::Conv(Conv::Bitcast, x), Ty::I32),
            Ty::F64 => self.put(Op::Conv(Conv::Bitcast, x), Ty::I64),
            Ty::I8 | Ty::I16 => {
                let y = self.put(Op::Conv(Conv::ZExt, x), Ty::I32);
                let k = self.put(Op::Const(if ty == Ty::I8 { 0x0101_0101 } else { 0x0001_0001 }), Ty::I32);
                self.bin(Bin::Mul, y, k)
            }
            _ => x,
        };
        let low = self.vec(VecOp::MOVD, x, None);
        self.vec(op(0x70).imm(if ty.size() == 8 { 0x44 } else { 0 }), low, None)
    }
    fn number(&mut self, k: u64, ty: Ty) -> Value {
        let k = self.put(Op::Const(k), ty);
        self.splat(k)
    }
    fn not(&mut self, x: Value) -> Value {
        let z = self.zero();
        let ones = self.vec(op(0x76), z, Some(z));
        self.vec(op(0xef), x, Some(ones))
    }
    fn compute(&mut self, o: Bin, ty: Ty, a: Value, b: Value, by: Option<u8>) -> Value {
        let w = width(ty);
        let float = |o: u8| VecOp::new(if ty == Ty::F64 { P } else { 0 }, 1, o);
        let code = match o {
            Bin::Add => op([0xfc, 0xfd, 0xfe, 0xd4][w as usize]),
            Bin::Sub => op(0xf8 + w),
            Bin::And => op(0xdb),
            Bin::Or => op(0xeb),
            Bin::Xor => op(0xef),
            Bin::FAdd => float(0x58),
            Bin::FMul => float(0x59),
            Bin::FSub => float(0x5c),
            Bin::FDiv => float(0x5e),
            Bin::Mul if ty == Ty::I16 => op(0xd5),
            Bin::Mul => {
                // Even and odd elements apart.
                let even = self.vec(op(0xf4), a, Some(b));
                let (x, y) = (self.vec(shift(0x73, 2, 32), a, None), self.vec(shift(0x73, 2, 32), b, None));
                let odd = self.vec(op(0xf4), x, Some(y));
                let even = self.vec(op(0x70).imm(8), even, None);
                let odd = self.vec(op(0x70).imm(8), odd, None);
                return self.vec(op(0x62), even, Some(odd));
            }
            Bin::Shl | Bin::Shr | Bin::Sar => {
                let by = by.unwrap();
                let ext = match o {
                    Bin::Shl => 6,
                    Bin::Shr => 2,
                    _ => 4,
                };
                if ty != Ty::I8 {
                    return self.vec(shift(0x70 + w, ext, by), a, None);
                }
                let r = self.vec(shift(0x71, ext, by), a, None);
                let mask = if o == Bin::Shl { 0xffu64 << by & 0xff } else { 0xff >> by };
                let mask = self.number(mask, Ty::I8);
                return self.vec(op(0xdb), r, Some(mask));
            }
            _ => unreachable!(),
        };
        self.vec(code, a, Some(b))
    }
    fn compare(&mut self, o: Cmp, ty: Ty, mut a: Value, mut b: Value) -> Value {
        let w = width(ty);
        if matches!(o, Cmp::Eq | Cmp::Ne) {
            let r = self.vec(op(0x74 + w), a, Some(b));
            return if o == Cmp::Ne { self.not(r) } else { r };
        }
        if matches!(o, Cmp::Ult | Cmp::Ule | Cmp::Ugt | Cmp::Uge) {
            let top = self.number(1 << (ty.bits() - 1), ty);
            a = self.vec(op(0xef), a, Some(top));
            b = self.vec(op(0xef), b, Some(top));
        }
        let greater = op(0x64 + w);
        match o {
            Cmp::Ugt | Cmp::Sgt => self.vec(greater, a, Some(b)),
            Cmp::Ult | Cmp::Slt => self.vec(greater, b, Some(a)),
            Cmp::Ule | Cmp::Sle => {
                let r = self.vec(greater, a, Some(b));
                self.not(r)
            }
            _ => {
                let r = self.vec(greater, b, Some(a));
                self.not(r)
            }
        }
    }
}

fn build(f: &mut Function, p: &Plan) {
    let [check, vpre, body, vend, spre] = [(); 5].map(|_| f.new_block());
    let head = Block(p.head);
    let end = *f.blocks[p.pre as usize].last().unwrap();
    f.insts[end.idx()].op = Op::Br(check);
    let lanes = 16 / p.ty.size() as i64;
    let each = lanes * p.times as i64;

    // How often the old loop would run, and if that is enough.
    let mut o = Out { f, at: check };
    let (_, start, step, bound, less) = p.end;
    let far = o.bin(Bin::Sub, bound, start);
    let by = o.int(step.trailing_zeros() as i64);
    let count = if step == 1 { far } else { o.bin(Bin::Shr, far, by) };
    let least = o.int(each);
    let mut good = o.put(Op::Cmp(Cmp::Ugt, count, least), Ty::I8);
    if less {
        let c = o.put(Op::Cmp(Cmp::Ult, start, bound), Ty::I8);
        good = o.bin(Bin::And, good, c);
    }
    let (arrays, which) = arrays(p);
    let starts: Vec<Value> = arrays
        .iter()
        .map(|(at, ..)| {
            let first = p.steps.iter().find(|s| s.0 == at.phi).unwrap().1;
            let mut v = first;
            if at.scale != 1 {
                let k = o.int(at.scale);
                v = o.bin(Bin::Mul, v, k);
            }
            if let Some(b) = at.base {
                v = o.bin(Bin::Add, b, v);
            }
            v
        })
        .collect();
    let size = o.int(p.ty.size() as i64);
    let bytes = o.bin(Bin::Mul, count, size);
    for (i, k) in pairs(p, &which) {
        // From the first element of the one that is read or written to the last.
        let [(x, xe), (y, ye)] = [i, k].map(|i| {
            let (from, to) = (o.plus(starts[i], arrays[i].1), o.plus(starts[i], arrays[i].2));
            (from, o.bin(Bin::Add, to, bytes))
        });
        let (x, y) = (o.put(Op::Cmp(Cmp::Ule, xe, y), Ty::I8), o.put(Op::Cmp(Cmp::Ule, ye, x), Ty::I8));
        let apart = o.bin(Bin::Or, x, y);
        good = o.bin(Bin::And, good, apart);
    }
    o.f.push(check, Op::CondBr { cond: good, t: vpre, f: spre }, None);

    // Before the new loop: how far it goes, and values that stay the same.
    o.at = vpre;
    let k = o.int(-1);
    let less_one = o.bin(Bin::Add, count, k);
    let mask = o.int(-each);
    let stop = o.bin(Bin::And, less_one, mask);
    let zero = o.int(0);
    let old = o.f.blocks[p.head as usize].clone();
    let mut own = vec![false; o.f.insts.len()];
    old.iter().for_each(|v| own[v.idx()] = true);
    let mut fixed: Map<u32, Value> = Map::default();
    let mut wide: Vec<bool> = vec![false; own.len()];
    let sums: Vec<Value> = p.sums.iter().map(|s| s.4).collect();
    let is_data = |f: &Function, wide: &[bool], v: Value| match f.inst(v).op {
        Op::Load(_) => true,
        Op::Bin(_, x, y) => wide[x.idx()] || wide[y.idx()] || sums.contains(&v),
        Op::Cmp(_, x, y) => wide[x.idx()] || wide[y.idx()],
        Op::Select { cond, .. } => wide[cond.idx()],
        Op::Conv(_, x) => wide[x.idx()],
        _ => false,
    };
    for &v in &old {
        wide[v.idx()] = is_data(o.f, &wide, v);
        let mut need = vec![];
        match o.f.inst(v).op {
            Op::Store { val, .. } => need.push(val),
            Op::Bin(Bin::Shl | Bin::Shr | Bin::Sar, x, _) if wide[v.idx()] => need.push(x),
            ref i if wide[v.idx()] && !matches!(i, Op::Load(_)) => i.for_each_operand(|x| need.push(x)),
            _ => {}
        }
        for x in need {
            let is_phi = matches!(o.f.inst(x).op, Op::Phi(_)) && own[x.idx()];
            if !wide[x.idx()] && !is_phi && !fixed.contains_key(&x.0) {
                // Constants of the loop are made again here.
                let y = if own[x.idx()] {
                    let i = o.f.inst(x).clone();
                    o.put(i.op, i.ty.unwrap())
                } else {
                    x
                };
                let s = o.splat(y);
                fixed.insert(x.0, s);
            }
        }
    }
    let one = old.iter().any(|&v| matches!(o.f.inst(v).op, Op::Cmp(..)) && wide[v.idx()]).then(|| o.number(1, p.ty));
    let first: Vec<Value> = p
        .sums
        .iter()
        .map(|s| {
            if s.2 == Bin::And {
                let z = o.zero();
                o.not(z)
            } else {
                o.zero()
            }
        })
        .collect();
    o.f.push(vpre, Op::Br(body), None);

    // The new loop.
    o.at = body;
    let i = o.put(Op::Phi(vec![]), Ty::I64);
    let mut totals: Vec<Vec<Value>> = first.iter().map(|_| (0..p.times).map(|_| o.put(Op::Phi(vec![]), Ty::V128)).collect()).collect();
    let phis = totals.clone();
    let size = p.ty.size() as i64;
    let by = o.int(size.trailing_zeros() as i64);
    let offset = o.bin(Bin::Shl, i, by);
    let places: Vec<Value> = starts.iter().map(|&s| o.bin(Bin::Add, s, offset)).collect();
    let places: Vec<Value> = p.accesses.iter().zip(&which).map(|(a, &k)| o.plus(places[k], a.at.off)).collect();
    #[allow(clippy::needless_range_loop)]
    for part in 0..p.times {
        let mut now: Map<u32, Value> = Map::default();
        let mut access = 0;
        for &v in &old {
            let get = |now: &Map<u32, Value>, x: Value| now.get(&x.0).or_else(|| fixed.get(&x.0)).copied().unwrap();
            // As a number, a test is 0 or 1.
            let number = |o: &mut Out, now: &Map<u32, Value>, x: Value| {
                let r = get(now, x);
                if !is_test(o.f, &wide, x) {
                    return r;
                }
                o.vec(op(0xdb), r, Some(one.unwrap()))
            };
            let inst = o.f.inst(v).op.clone();
            match inst {
                Op::Load(_) => {
                    let ptr = o.plus(places[access], 16 * part as i64);
                    access += 1;
                    let x = o.put(Op::Load(ptr), Ty::V128);
                    now.insert(v.0, x);
                }
                Op::Store { val, .. } => {
                    let ptr = o.plus(places[access], 16 * part as i64);
                    access += 1;
                    let val = number(&mut o, &now, val);
                    o.f.push(body, Op::Store { ptr, val }, None);
                }
                _ if !wide[v.idx()] => {}
                Op::Bin(b, x, y) => {
                    if let Some(k) = sums.iter().position(|&s| s == v) {
                        let x = number(&mut o, &now, p.sums[k].3);
                        totals[k][part] = o.compute(b, p.ty, totals[k][part], x, None);
                        continue;
                    }
                    let by = matches!(b, Bin::Shl | Bin::Shr | Bin::Sar).then(|| constant(o.f, y).unwrap() as u8);
                    if is_test(o.f, &wide, v) {
                        let r = o.compute(b, p.ty, get(&now, x), get(&now, y), None);
                        now.insert(v.0, r);
                        continue;
                    }
                    let a = number(&mut o, &now, x);
                    let c = if by.is_some() { a } else { number(&mut o, &now, y) };
                    let r = o.compute(b, p.ty, a, c, by);
                    now.insert(v.0, r);
                }
                Op::Cmp(c, x, y) => {
                    let (x, y) = (number(&mut o, &now, x), number(&mut o, &now, y));
                    let r = o.compare(c, p.ty, x, y);
                    now.insert(v.0, r);
                }
                Op::Select { cond, t, f: e } => {
                    let c = get(&now, cond);
                    let (x, y) = (number(&mut o, &now, t), number(&mut o, &now, e));
                    let (x, y) = (o.vec(op(0xdb), c, Some(x)), o.vec(op(0xdf), c, Some(y)));
                    let r = o.vec(op(0xeb), x, Some(y));
                    now.insert(v.0, r);
                }
                Op::Conv(_, x) => {
                    let r = number(&mut o, &now, x);
                    now.insert(v.0, r);
                }
                _ => {}
            }
        }
    }
    let next = o.plus(i, each);
    let c = o.put(Op::Cmp(Cmp::Ne, next, stop), Ty::I8);
    o.f.push(body, Op::CondBr { cond: c, t: body, f: vend }, None);
    o.f.insts[i.idx()].op = Op::Phi(vec![(vpre, zero), (body, next)]);
    for (k, list) in phis.iter().enumerate() {
        for (part, &v) in list.iter().enumerate() {
            o.f.insts[v.idx()].op = Op::Phi(vec![(vpre, first[k]), (body, totals[k][part])]);
        }
    }

    // After it: the sums of all elements, and where the old loop goes on.
    o.at = vend;
    let mut inputs = vec![];
    for (k, &(phi, start, b, ..)) in p.sums.iter().enumerate() {
        let mut v = totals[k][0];
        for &x in &totals[k][1..] {
            v = o.compute(b, p.ty, v, x, None);
        }
        let slot = Value(o.f.insts.len() as u32);
        o.f.insts.push(Inst { op: Op::Alloca { size: 16, align: 16 }, ty: Some(Ty::I64) });
        o.f.blocks[0].insert(0, slot);
        o.f.push(vend, Op::Store { ptr: slot, val: v }, None);
        let mut sum = start;
        for lane in 0..lanes {
            let q = o.plus(slot, lane * size);
            let x = o.put(Op::Load(q), p.ty);
            sum = o.bin(b, sum, x);
        }
        inputs.push((phi, start, sum));
    }
    for &(phi, start, step) in &p.steps {
        let k = o.int(step);
        let far = o.bin(Bin::Mul, stop, k);
        let v = o.bin(Bin::Add, start, far);
        inputs.push((phi, start, v));
    }
    o.f.push(vend, Op::Br(spre), None);
    o.at = spre;
    for (phi, start, v) in inputs {
        let ty = o.f.ty(phi);
        let x = o.put(Op::Phi(vec![(check, start), (vend, v)]), ty);
        let Op::Phi(list) = &mut o.f.insts[phi.idx()].op else { unreachable!() };
        for i in list.iter_mut().filter(|i| i.0.0 == p.pre) {
            *i = (spre, x);
        }
    }
    o.f.push(spre, Op::Br(head), None);
}

/// Tells whether anything changed.
pub fn vectorize(f: &mut Function) -> bool {
    let mut s = Shape::new(f);
    if !s.loops.iter().any(|l| l.blocks.len() == 1) {
        return false;
    }
    if entries(f, &s) {
        s = Shape::new(f);
    }
    let plans: Vec<Plan> = s.loops.iter().filter_map(|l| plan(f, &s, l)).filter(|p| pairs(p, &arrays(p).1).len() <= MAX_CHECKS).collect();
    plans.iter().for_each(|p| build(f, p));
    !plans.is_empty()
}

/// The arrays of all accesses, each with its first and its last offset, and which one an access is in:
/// `a[i - 1]` and `a[i + 1]` are in the same.
fn arrays(p: &Plan) -> (Vec<(Place, i64, i64)>, Vec<usize>) {
    let mut list: Vec<(Place, i64, i64)> = vec![];
    let which = p
        .accesses
        .iter()
        .map(|a| {
            let (at, off) = (Place { off: 0, ..a.at }, a.at.off);
            match list.iter().position(|x| x.0 == at) {
                Some(k) => {
                    list[k].1 = list[k].1.min(off);
                    list[k].2 = list[k].2.max(off);
                    k
                }
                None => {
                    list.push((at, off, off));
                    list.len() - 1
                }
            }
        })
        .collect();
    (list, which)
}
/// The arrays that must not overlap, as one of them is written.
fn pairs(p: &Plan, which: &[usize]) -> Vec<(usize, usize)> {
    let mut list = vec![];
    for (a, &i) in p.accesses.iter().zip(which).filter(|a| a.0.store) {
        for (b, &k) in p.accesses.iter().zip(which) {
            // In one array it is the same element, or `plan` has refused.
            if a.at != b.at && i != k && !list.contains(&(i, k)) && !list.contains(&(k, i)) {
                list.push((i, k));
            }
        }
    }
    list
}
