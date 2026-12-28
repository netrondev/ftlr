//! Tests that can only have one outcome, because of how small or large a number can be: after FTLC's
//! `ir/ranges.cpp`.
//!
//! `for i in 1..n + 1 { a[i + 1] }` with a known `n` and length needs no test of the index. Each
//! integer has a smallest and a largest value here, as signed numbers of its type. They come from how
//! it is made, from the branches on the way, and for the counter of a loop from its test: if it holds
//! in one round, the next value is at most a step further.

use crate::cfg::{Graph, NONE, last};
use crate::loops::place;
use crate::simplify::cmp_not;
use crate::util::{mask, signed};
use ftl_ir::*;

const MAX_BLOCKS: usize = 1500;
type Range = (i64, i64);

fn full(ty: Ty) -> Range {
    if ty.is_wide() || ty.is_float() || ty.size() == 8 {
        return (i64::MIN, i64::MAX);
    }
    let top = (mask(ty) >> 1) as i64;
    (-top - 1, top)
}
fn number(ty: Ty) -> bool {
    !ty.is_wide() && !ty.is_float()
}
/// The range, or everything if some of it does not fit in the type and wraps.
fn fit(ty: Ty, lo: i128, hi: i128) -> Range {
    let all = full(ty);
    if lo >= all.0 as i128 && hi <= all.1 as i128 { (lo as i64, hi as i64) } else { all }
}
fn both(a: Range, b: Range) -> Range {
    let r = (a.0.max(b.0), a.1.min(b.1));
    // Nothing is left on a way that is never taken.
    if r.0 <= r.1 { r } else { a }
}

struct Walk<'a> {
    f: &'a Function,
    now: Vec<Range>,
    /// Whether the value is made on the way to this block.
    seen: Vec<bool>,
    undo: Vec<(Value, Range)>,
}

impl Walk<'_> {
    /// What is known about a value here, also from what it is made of.
    fn get(&self, v: Value, depth: u32) -> Range {
        let r = self.now[v.idx()];
        if depth == 0 || r.0 == r.1 { r } else { both(r, self.made(v, depth)) }
    }

    fn made(&self, v: Value, depth: u32) -> Range {
        let ty = self.f.ty(v);
        let all = full(ty);
        let get = |v: Value| self.get(v, depth - 1);
        match self.f.inst(v).op {
            Op::Const(k) => (signed(ty, k), signed(ty, k)),
            Op::Cmp(..) | Op::Ovf(..) => (0, 1),
            Op::Un(Un::Popcnt | Un::Clz | Un::Ctz, x) => (0, self.f.ty(x).bits() as i64),
            Op::Select { t, f, .. } if number(ty) => {
                let (a, b) = (get(t), get(f));
                (a.0.min(b.0), a.1.max(b.1))
            }
            Op::Conv(op, x) if number(ty) && number(self.f.ty(x)) => {
                let (r, from) = (get(x), self.f.ty(x));
                match op {
                    Conv::SExt => r,
                    Conv::ZExt if r.0 >= 0 => r,
                    Conv::ZExt => (0, mask(from) as i64),
                    Conv::Trunc | Conv::Bitcast => fit(ty, r.0 as i128, r.1 as i128),
                    _ => all,
                }
            }
            Op::Bin(op, x, y) if number(ty) => {
                let (a, b) = (get(x), get(y));
                let wide = |r: Range| (r.0 as i128, r.1 as i128);
                let ((al, ah), (bl, bh)) = (wide(a), wide(b));
                let shift = if b.0 == b.1 && b.0 >= 0 && b.0 < ty.bits() as i64 { Some(b.0 as u32) } else { None };
                match op {
                    Bin::Add => fit(ty, al + bl, ah + bh),
                    Bin::Sub => fit(ty, al - bh, ah - bl),
                    Bin::Mul if a.0 >= 0 && b.0 >= 0 => fit(ty, al * bl, ah.saturating_mul(bh)),
                    Bin::Shl
                        if let Some(k) = shift
                            && a.0 >= 0 =>
                    {
                        fit(ty, al << k, ah << k)
                    }
                    Bin::Shr if let Some(k) = shift => {
                        if a.0 >= 0 {
                            (a.0 >> k, a.1 >> k)
                        } else if k > 0 {
                            (0, (mask(ty) >> k) as i64)
                        } else {
                            a
                        }
                    }
                    Bin::Sar if let Some(k) = shift => (a.0 >> k, a.1 >> k),
                    Bin::And if a.0 >= 0 && b.0 >= 0 => (0, a.1.min(b.1)),
                    Bin::And if a.0 >= 0 => (0, a.1),
                    Bin::And if b.0 >= 0 => (0, b.1),
                    Bin::Or | Bin::Xor if a.0 >= 0 && b.0 >= 0 => (0, (u64::MAX >> ((a.1 | b.1) as u64).leading_zeros().min(63)) as i64),
                    Bin::UDiv | Bin::SDiv if a.0 >= 0 && b.0 > 0 => (a.0 / b.1, a.1 / b.0),
                    Bin::URem | Bin::SRem if a.0 >= 0 && b.0 > 0 => (0, a.1.min(b.1 - 1)),
                    Bin::URem if b.0 > 0 => (0, b.1 - 1),
                    Bin::SRem if b.0 > 0 => (1 - b.1, b.1 - 1),
                    _ => all,
                }
            }
            _ => all,
        }
    }

    fn narrow(&mut self, v: Value, to: Range, depth: u32) {
        if matches!(self.f.inst(v).op, Op::Const(_)) {
            return;
        }
        let old = self.now[v.idx()];
        let new = both(old, to);
        if new != old {
            self.undo.push((v, old));
            self.now[v.idx()] = new;
        }
        // `x + 1` says as much about `x`.
        if let Op::Bin(Bin::Add, x, k) = self.f.inst(v).op
            && let Op::Const(k) = self.f.inst(k).op
            && depth > 0
        {
            let (ty, k) = (self.f.ty(v), signed(self.f.ty(v), k) as i128);
            let (lo, hi, all) = (to.0 as i128 - k, to.1 as i128 - k, full(ty));
            if lo >= all.0 as i128 && hi <= all.1 as i128 {
                self.narrow(x, (lo as i64, hi as i64), depth - 1);
            }
        }
    }

    /// What a branch says about the numbers that it compares.
    fn learn(&mut self, cond: Value, holds: bool, depth: u32) {
        match self.f.inst(cond).op {
            Op::Bin(Bin::And, a, b) if holds && depth > 0 => {
                self.learn(a, true, depth - 1);
                self.learn(b, true, depth - 1);
            }
            Op::Bin(Bin::Or, a, b) if !holds && depth > 0 => {
                self.learn(a, false, depth - 1);
                self.learn(b, false, depth - 1);
            }
            Op::Cmp(op, a, b) if number(self.f.ty(a)) => {
                let Some(op) = (if holds { Some(op) } else { cmp_not(op) }) else { return };
                let (x, y) = (self.get(a, 3), self.get(b, 3));
                let (lo, hi) = full(self.f.ty(a));
                let up = |k: i64| k.saturating_add(1);
                let down = |k: i64| k.saturating_sub(1);
                // `a < b`, or `a <= b`.
                let less = |s: &mut Self, (a, x): (Value, Range), (b, y): (Value, Range), equal: bool, sign: bool| {
                    let (top, least) = if equal { (y.1, x.0) } else { (down(y.1), up(x.0)) };
                    if sign {
                        s.narrow(a, (lo, top), 1);
                        s.narrow(b, (least, hi), 1);
                    } else if y.0 >= 0 {
                        // A number below one without the top bit has none either.
                        s.narrow(a, (0, top), 1);
                        if x.0 >= 0 {
                            s.narrow(b, (least, hi), 1);
                        }
                    }
                };
                match op {
                    Cmp::Eq => {
                        self.narrow(a, y, 1);
                        self.narrow(b, x, 1);
                    }
                    Cmp::Ne => {
                        let not =
                            |r: Range, k: Range| if k.0 != k.1 { r } else { (r.0 + (r.0 == k.0 && r.0 < r.1) as i64, r.1 - (r.1 == k.0 && r.0 < r.1) as i64) };
                        self.narrow(a, not(x, y), 1);
                        self.narrow(b, not(y, x), 1);
                    }
                    Cmp::Slt | Cmp::Ult => less(self, (a, x), (b, y), false, op == Cmp::Slt),
                    Cmp::Sle | Cmp::Ule => less(self, (a, x), (b, y), true, op == Cmp::Sle),
                    Cmp::Sgt | Cmp::Ugt => less(self, (b, y), (a, x), false, op == Cmp::Sgt),
                    Cmp::Sge | Cmp::Uge => less(self, (b, y), (a, x), true, op == Cmp::Sge),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn decide(&self, cond: Value) -> Option<bool> {
        let Op::Cmp(op, a, b) = self.f.inst(cond).op else { return None };
        if !number(self.f.ty(a)) {
            return None;
        }
        let (x, y) = (self.get(a, 3), self.get(b, 3));
        let less = |x: Range, y: Range, sign: bool| {
            if !sign && (x.0 < 0 || y.0 < 0) {
                None
            } else if x.1 < y.0 {
                Some(true)
            } else if x.0 >= y.1 {
                Some(false)
            } else {
                None
            }
        };
        match op {
            Cmp::Eq | Cmp::Ne if x.1 < y.0 || y.1 < x.0 => Some(op == Cmp::Ne),
            Cmp::Eq | Cmp::Ne if x.0 == x.1 && x == y => Some(op == Cmp::Eq),
            Cmp::Slt | Cmp::Ult => less(x, y, op == Cmp::Slt),
            Cmp::Sgt | Cmp::Ugt => less(y, x, op == Cmp::Sgt),
            Cmp::Sge | Cmp::Uge => less(x, y, op == Cmp::Sge).map(|r| !r),
            Cmp::Sle | Cmp::Ule => less(y, x, op == Cmp::Sle).map(|r| !r),
            _ => None,
        }
    }

    /// The range of a counter at the top of its loop, whose blocks have not been seen yet.
    fn counter(&self, g: &Graph, idom: &[u32], p: Value, start: Value, (latch, next): (u32, Value), head: u32) -> Option<Range> {
        let ty = self.f.ty(p);
        let (i, step) = place(self.f, next);
        let step = signed(ty, step as u64) as i128;
        if i != p || step == 0 {
            return None;
        }
        let first = self.get(start, 3);
        let all = full(ty);
        // Every test on the way from the top to the end holds when the next round starts.
        let mut b = latch;
        let mut edge = (latch, head);
        loop {
            if let Op::CondBr { cond, t, f: e } = *last(self.f, edge.0)
                && t != e
                && let Op::Cmp(op, x, y) = self.f.inst(cond).op
                && let Some(op) = if t.0 == edge.1 { Some(op) } else { cmp_not(op) }
            {
                for (x, y, op) in [(x, y, Some(op)), (y, x, turned(op))] {
                    let (Some(op), (c, off)) = (op, place(self.f, x)) else { continue };
                    let off = signed(ty, off as u64) as i128;
                    if c != p || off != 0 && off != step {
                        continue;
                    }
                    let end = self.get(y, 3);
                    // The other phis at the top have been seen, but change too.
                    let fixed = matches!(self.f.inst(y).op, Op::Const(_)) || self.seen[y.idx()] && !self.f.blocks[head as usize].contains(&y);
                    if let Some(r) = reach(op, first, end, off, step, fixed, all) {
                        return Some(r);
                    }
                }
            }
            if b == head {
                return None;
            }
            // Up to the block that every way to this one leads through; it decides if it is the only one before it.
            loop {
                let up = g.order[idom[g.rpo[b as usize] as usize] as usize];
                let only = g.preds(b) == [up];
                let from = b;
                b = up;
                if g.rpo[b as usize] < g.rpo[head as usize] {
                    return None;
                }
                if only {
                    edge = (up, from);
                    break;
                }
                if b == head {
                    return None;
                }
            }
        }
    }
}

/// The comparison with its sides changed.
fn turned(op: Cmp) -> Option<Cmp> {
    Some(match op {
        Cmp::Eq | Cmp::Ne => op,
        Cmp::Slt => Cmp::Sgt,
        Cmp::Sgt => Cmp::Slt,
        Cmp::Sle => Cmp::Sge,
        Cmp::Sge => Cmp::Sle,
        Cmp::Ult => Cmp::Ugt,
        Cmp::Ugt => Cmp::Ult,
        Cmp::Ule => Cmp::Uge,
        Cmp::Uge => Cmp::Ule,
        _ => return None,
    })
}

/// All values of a counter that starts in `first` and takes a step whenever `counter + off op end`.
fn reach(op: Cmp, first: Range, end: Range, off: i128, step: i128, fixed: bool, all: Range) -> Option<Range> {
    let unsigned = matches!(op, Cmp::Ult | Cmp::Ule | Cmp::Ugt | Cmp::Uge);
    if unsigned && (first.0 < 0 || end.0 < 0) {
        return None;
    }
    let (f0, f1, e0, e1) = (first.0 as i128, first.1 as i128, end.0 as i128, end.1 as i128);
    // The last value for which the test holds.
    let edge = match op {
        Cmp::Slt | Cmp::Ult if step > 0 => e1 - 1,
        Cmp::Sle | Cmp::Ule if step > 0 => e1,
        Cmp::Sgt | Cmp::Ugt if step < 0 => e0 + 1,
        Cmp::Sge | Cmp::Uge if step < 0 => e0,
        // It meets the end, since it starts on the right side of it and takes all steps to it.
        Cmp::Ne if fixed && step == 1 && f1 + off <= e0 => e1 - 1,
        Cmp::Ne if fixed && step == -1 && f0 + off >= e1 => e0 + 1,
        Cmp::Ne if fixed && f0 == f1 && e0 == e1 && (e0 - f0 - off) % step == 0 && (e0 - f0 - off) / step >= 0 => e0 - step,
        _ => return None,
    };
    let next = edge - off + step;
    let (lo, hi) = if step > 0 { (f0, f1.max(next)) } else { (f0.min(next), f1) };
    // No step and no test may wrap.
    let (least, most) = (all.0 as i128, all.1 as i128);
    let good = |k: i128| k >= least && k <= most && (!unsigned || k >= 0);
    let way = |k: i128| good(k) && good(k + off);
    // One step further than `edge` is the last one, so that only values up to it are tested.
    if way(lo) && way(hi) { Some((lo as i64, hi as i64)) } else { None }
}

/// Tells whether anything changed.
pub fn ranges(f: &mut Function) -> bool {
    let tests = |f: &Function| f.blocks.iter().any(|b| matches!(b.last(), Some(&v) if matches!(f.inst(v).op, Op::CondBr { .. })));
    if f.blocks.len() < 4 || f.blocks.len() > MAX_BLOCKS || !tests(f) {
        return false;
    }
    let g = Graph::new(f);
    let idom = g.dominators();
    let n = g.order.len();
    let mut below: Vec<Vec<u32>> = vec![vec![]; n];
    (1..n).rev().for_each(|k| below[idom[k] as usize].push(k as u32));
    let now = f
        .insts
        .iter()
        .map(|i| i.ty.map_or((i64::MIN, i64::MAX), |ty| if let Op::Const(k) = i.op { (signed(ty, k), signed(ty, k)) } else { full(ty) }))
        .collect();
    let mut w = Walk { f, now, seen: vec![false; f.insts.len()], undo: vec![] };
    // What the ways to a block bring for its phis.
    let mut brought: crate::util::Map<u32, Range> = Default::default();
    let mut known: Vec<(Value, u32, bool)> = vec![];
    let mut plain: Vec<Value> = vec![];
    let mut work: Vec<(u32, usize)> = vec![(0, NONE as usize)];
    while let Some((k, back)) = work.pop() {
        if back != NONE as usize {
            while w.undo.len() > back {
                let (v, r) = w.undo.pop().unwrap();
                w.now[v.idx()] = r;
            }
            continue;
        }
        let b = g.order[k as usize];
        work.push((k, w.undo.len()));
        if let [p] = *g.preds(b)
            && let Op::CondBr { cond, t, f: e } = *last(f, p)
            && t != e
        {
            w.learn(cond, t.0 == b, 3);
        }
        let ways = g.preds(b);
        let loops = ways.iter().any(|&p| g.rpo[p as usize] >= k);
        for &v in &f.blocks[b as usize] {
            let i = f.inst(v);
            let Some(ty) = i.ty.filter(|&t| number(t)) else {
                match i.op {
                    Op::Conv(Conv::UIToF, x) if w.get(x, 3).0 >= 0 && f.ty(x).size() == 8 => plain.push(v),
                    Op::CondBr { cond, .. } => known.extend(w.decide(cond).map(|r| (v, b, r))),
                    _ => {}
                }
                continue;
            };
            let r = match &i.op {
                Op::Phi(_) if !loops => brought.get(&v.0).copied().unwrap_or(full(ty)),
                Op::Phi(inputs) => match inputs[..] {
                    [x, y] => {
                        let (x, y) = if g.rpo[x.0.idx()] < k { (x, y) } else { (y, x) };
                        if g.rpo[x.0.idx()] < k { w.counter(&g, &idom, v, x.1, (y.0.0, y.1), b).unwrap_or(full(ty)) } else { full(ty) }
                    }
                    _ => full(ty),
                },
                Op::Cmp(..) => {
                    known.extend(w.decide(v).map(|r| (v, b, r)));
                    (0, 1)
                }
                _ => w.made(v, 3),
            };
            w.now[v.idx()] = r;
            w.seen[v.idx()] = true;
        }
        // The ways out, with what the branch says there.
        let mut next = vec![];
        last(f, b).for_each_successor(|s| {
            if g.rpo[s.idx()] > k && !next.contains(&s) {
                next.push(s)
            }
        });
        for s in next {
            if !matches!(f.inst(f.blocks[s.idx()][0]).op, Op::Phi(_)) {
                continue;
            }
            let back = w.undo.len();
            if let Op::CondBr { cond, t, f: e } = *last(f, b)
                && t != e
            {
                w.learn(cond, t == s, 3);
            }
            for &v in &f.blocks[s.idx()] {
                let Op::Phi(inputs) = &f.inst(v).op else { break };
                if !number(f.ty(v)) {
                    continue;
                }
                let Some(x) = inputs.iter().find(|x| x.0.0 == b) else { continue };
                let r = w.get(x.1, 3);
                brought.entry(v.0).and_modify(|o| *o = (o.0.min(r.0), o.1.max(r.1))).or_insert(r);
            }
            while w.undo.len() > back {
                let (v, r) = w.undo.pop().unwrap();
                w.now[v.idx()] = r;
            }
        }
        work.extend(below[k as usize].iter().map(|&c| (c, NONE as usize)));
    }
    let any = !known.is_empty() || !plain.is_empty();
    for v in plain {
        let Op::Conv(op, _) = &mut f.insts[v.idx()].op else { unreachable!() };
        *op = Conv::SIToF;
    }
    for (v, b, holds) in known {
        if let Op::CondBr { t, f: e, .. } = f.insts[v.idx()].op {
            // Only this branch: elsewhere the same test may not be settled.
            let b = b as usize;
            let c = Value(f.insts.len() as u32);
            f.insts.push(Inst { op: Op::Const(holds as u64), ty: Some(Ty::I8) });
            let at = f.blocks[b].len() - 1;
            f.blocks[b].insert(at, c);
            f.insts[v.idx()].op = Op::CondBr { cond: c, t, f: e };
        } else {
            f.insts[v.idx()].op = Op::Const(holds as u64);
        }
    }
    any
}
