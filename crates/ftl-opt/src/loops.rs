//! Work that a loop does again and again for the same result: after FTLC's `ir/licm.cpp`,
//! `ir/loadpromote.cpp` and `ir/promote.cpp`.
//!
//! First the test at the top of a loop is copied to its end, so that what follows it is certain to
//! run once the loop is entered. Then values that never change move in front of the loop, and memory
//! that only the loop uses stays in registers until it ends.

use crate::cfg::{Graph, NONE, last};
use crate::simplify::{Locals, PRIVATE, SHARED, cmp_not, escapes, same_object, sees};
use crate::thread::{Join, copy, join, weight};
use crate::util::{Map, Subst};
use ftl_ir::*;

/// Functions and loops of more blocks take too long for what they gain.
const MAX_BLOCKS: usize = 1500;
const MAX_LOOP: usize = 300;
/// What may be written twice.
const MAX_TEST: usize = 12;
const MAX_KEPT: usize = 6;

pub struct Loop {
    pub head: u32,
    pub latches: Vec<u32>,
    /// In reverse postorder.
    pub blocks: Vec<u32>,
}

pub struct Shape {
    pub g: Graph,
    idom: Vec<u32>,
    /// The inner ones first.
    pub loops: Vec<Loop>,
}

impl Shape {
    pub fn new(f: &Function) -> Shape {
        let g = Graph::new(f);
        let idom = g.dominators();
        let mut s = Shape { g, idom, loops: vec![] };
        for (k, &h) in s.g.order.iter().enumerate() {
            let latches: Vec<u32> = s.g.preds(h).iter().copied().filter(|&p| s.g.rpo[p as usize] >= k as u32).collect();
            if latches.is_empty() || !latches.iter().all(|&l| s.holds(h, l)) {
                continue;
            }
            let mut blocks = vec![h];
            let mut work = latches.clone();
            while let Some(b) = work.pop() {
                if !blocks.contains(&b) {
                    blocks.push(b);
                    work.extend(s.g.preds(b));
                    if blocks.len() > MAX_LOOP {
                        break;
                    }
                }
            }
            if blocks.len() <= MAX_LOOP {
                blocks.sort_by_key(|&b| s.g.rpo[b as usize]);
                s.loops.push(Loop { head: h, latches, blocks });
            }
        }
        s.loops.sort_by_key(|l| l.blocks.len());
        s
    }
    /// Whether every way to `b` leads through `a`.
    pub fn holds(&self, a: u32, b: u32) -> bool {
        let (a, mut b) = (self.g.rpo[a as usize], self.g.rpo[b as usize]);
        while b > a {
            b = self.idom[b as usize];
        }
        a == b
    }
}

pub fn has_loop(f: &Function) -> bool {
    // A block with a smaller number is not always one before it, but without any there is no loop.
    f.blocks.iter().enumerate().any(|(k, b)| {
        let mut back = false;
        f.inst(*b.last().unwrap()).op.for_each_successor(|s| back |= s.idx() <= k);
        back
    })
}

/// Tells whether anything changed.
pub fn improve(f: &mut Function, m: &Module) -> bool {
    if f.blocks.len() > MAX_BLOCKS || !has_loop(f) {
        return false;
    }
    let mut any = false;
    let s = Shape::new(f);
    if s.loops.is_empty() {
        return false;
    }
    for l in &s.loops {
        any |= last_round(f, &s, l);
    }
    if any {
        crate::cfg::clean(f);
    }
    let s = if any { Shape::new(f) } else { s };
    let heads: Vec<u32> = s.loops.iter().map(|l| l.head).collect();
    let mut s = Some(s);
    for h in heads.into_iter().take(40) {
        let shape = s.take().unwrap_or_else(|| Shape::new(f));
        match shape.loops.iter().find(|l| l.head == h) {
            Some(l) if rotate(f, &shape, l) => any = true,
            _ => s = Some(shape),
        }
    }
    let mut s = s.unwrap_or_else(|| Shape::new(f));
    if entries(f, &s) {
        s = Shape::new(f);
    }
    if any {
        single_phis(f);
    }
    any |= hoist(f, &s, m);
    if crate::unswitch::unswitch(f, &s) {
        crate::cfg::clean(f);
        s = Shape::new(f);
        if entries(f, &s) {
            s = Shape::new(f);
        }
        hoist(f, &s, m);
        any = true;
    }
    any |= step_by(f, &s);
    any |= regroup(f, &s);
    any |= keep(f, s, m);
    any
}

/// Replaces phis that can only have one value, such as `x = Phi(x, y)`.
fn single_phis(f: &mut Function) {
    let mut subst = Subst::new(f.insts.len());
    let phis: Vec<Value> = f.blocks.iter().flat_map(|b| b.iter().copied().take_while(|v| matches!(f.inst(*v).op, Op::Phi(_)))).collect();
    let mut gone = vec![false; f.insts.len()];
    let mut again = true;
    while std::mem::take(&mut again) {
        for &v in &phis {
            let Op::Phi(inputs) = &f.inst(v).op else { unreachable!() };
            if gone[v.idx()] {
                continue;
            }
            let mut one = None;
            let same = inputs.iter().all(|i| {
                let x = subst.find(i.1);
                x == v || *one.get_or_insert(x) == x
            });
            if let (true, Some(x)) = (same, one) {
                subst.set(v, x);
                (gone[v.idx()], again) = (true, true);
            }
        }
    }
    for b in &mut f.blocks {
        b.retain(|v| !gone[v.idx()]);
        for v in b {
            f.insts[v.idx()].op.for_each_operand_mut(|x| *x = subst.find(*x));
        }
    }
}

/// `for i in a..=n` asks for `i <= n` and remembers whether `i` was the largest number there is. In
/// the loop `i <= n` holds, so that it ends in both cases when `i == n`, and one test is enough.
fn last_round(f: &mut Function, s: &Shape, l: &Loop) -> bool {
    let Some(pre) = front(s, l) else { return false };
    let h = l.head;
    let inside = |b: u32| l.blocks.binary_search_by_key(&s.g.rpo[b as usize], |x| s.g.rpo[*x as usize]).is_ok();
    // The top: `if flag { exit }`, then `if !(i <= n) { exit }`.
    let Op::CondBr { cond: flag, t: exit, f: second } = *last(f, h) else { return false };
    if inside(exit.0) || !inside(second.0) || s.g.preds(second.0) != [h] {
        return false;
    }
    let Op::CondBr { cond, t, f: e } = *last(f, second.0) else { return false };
    let Op::Cmp(op, a, b) = f.inst(cond).op else { return false };
    let (op, body) = if e == exit {
        (op, t)
    } else if t == exit
        && let Some(op) = cmp_not(op)
    {
        (op, e)
    } else {
        return false;
    };
    let (i, n, signed) = match op {
        Cmp::Ule => (a, b, false),
        Cmp::Uge => (b, a, false),
        Cmp::Sle => (a, b, true),
        Cmp::Sge => (b, a, true),
        _ => return false,
    };
    if !inside(body.0) || f.blocks[second.idx()].iter().any(|&v| v != cond && !matches!(f.inst(v).op, Op::Const(_) | Op::CondBr { .. })) {
        return false;
    }
    // Both start with something and always go on with the same.
    let parts = |v: Value| {
        let Op::Phi(inputs) = &f.inst(v).op else { return None };
        if !f.blocks[h as usize].contains(&v) {
            return None;
        }
        let start = inputs.iter().find(|x| x.0.0 == pre)?.1;
        let mut again = inputs.iter().filter(|x| x.0.0 != pre).map(|x| x.1);
        let next = again.next()?;
        again.all(|x| x == next).then_some((start, next))
    };
    let (Some((start, next)), Some((zero, full))) = (parts(i), parts(flag)) else { return false };
    let ty = f.ty(i);
    let most = if signed { crate::util::mask(ty) >> 1 } else { crate::util::mask(ty) };
    let is = |v: Value, k: u64| matches!(f.inst(v).op, Op::Const(x) if x & crate::util::mask(ty) == k);
    let is_full = match f.inst(full).op {
        Op::Cmp(Cmp::Eq, a, b) => a == i && is(b, most),
        Op::Cmp(Cmp::Uge, a, b) => !signed && a == i && is(b, most),
        Op::Cmp(Cmp::Sge, a, b) => signed && a == i && is(b, most),
        _ => false,
    };
    if ty.is_wide() || !is(zero, 0) || !is_full || !matches!(f.inst(next).op, Op::Bin(Bin::Add, a, b) if a == i && is(b, 1)) {
        return false;
    }
    // Nobody else asks for the flag, `n` stays the same, and both ways out are one.
    let mut good = true;
    for (b, list) in f.blocks.iter().enumerate() {
        for &v in list {
            good &= v != n || !inside(b as u32) || matches!(f.inst(v).op, Op::Const(_));
            f.inst(v)
                .op
                .for_each_operand(|x| good &= x != flag && x != full || x == flag && v == *f.blocks[h as usize].last().unwrap() || x == full && v == flag);
        }
    }
    for &v in &f.blocks[exit.idx()] {
        let Op::Phi(inputs) = &f.inst(v).op else { break };
        let of = |b: u32| inputs.iter().find(|x| x.0.0 == b).map(|x| x.1);
        good &= of(h) == of(second.0);
    }
    if !good {
        return false;
    }
    // In front: whether it runs at all, and where it ends.
    let mut list = vec![];
    let mut put = |f: &mut Function, op: Op, ty: Ty| {
        let v = Value(f.insts.len() as u32);
        f.insts.push(Inst { op, ty: Some(ty) });
        list.push(v);
        v
    };
    let n = if let Op::Const(_) = f.inst(n).op {
        let op = f.inst(n).op.clone();
        put(f, op, ty)
    } else {
        n
    };
    let one = put(f, Op::Const(1), ty);
    let end = put(f, Op::Bin(Bin::Add, n, one), ty);
    let none = put(f, Op::Cmp(if signed { Cmp::Sgt } else { Cmp::Ugt }, start, n), Ty::I8);
    let to = &mut f.blocks[pre as usize];
    let k = to.len() - 1;
    to.splice(k..k, list);
    let Op::Phi(inputs) = &mut f.insts[flag.idx()].op else { unreachable!() };
    inputs.iter_mut().filter(|x| x.0.0 == pre).for_each(|x| x.1 = none);
    f.insts[full.idx()].op = Op::Cmp(Cmp::Eq, next, end);
    f.blocks.iter_mut().for_each(|b| b.retain(|&v| v != full));
    if let [latch] = l.latches[..] {
        let to = &mut f.blocks[latch as usize];
        to.insert(to.len() - 1, full);
    } else {
        let home = f.blocks.iter_mut().find(|b| b.contains(&next)).unwrap();
        let k = home.iter().position(|&v| v == next).unwrap();
        home.insert(k + 1, full);
    }
    let br = *f.blocks[second.idx()].last().unwrap();
    f.insts[br.idx()].op = Op::Br(body);
    for k in 0..f.blocks[exit.idx()].len() {
        let v = f.blocks[exit.idx()][k];
        let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { break };
        inputs.retain(|x| x.0 != second);
    }
    true
}

/// `i * 4800` in a loop that counts `i` up is another counter, that goes up by 4800.
fn step_by(f: &mut Function, s: &Shape) -> bool {
    let mut any = false;
    for l in &s.loops {
        let (Some(pre), &[latch]) = (front(s, l), &l.latches[..]) else { continue };
        // Only in the innermost: around another loop it would take a register from that.
        if s.loops.iter().any(|o| o.head != l.head && l.blocks.contains(&o.head)) {
            continue;
        }
        let mut made: Vec<(Value, u64, Value)> = vec![];
        for &b in &l.blocks {
            for k in 0..f.blocks[b as usize].len() {
                let v = f.blocks[b as usize][k];
                let Op::Bin(Bin::Mul, i, by) = f.inst(v).op else { continue };
                let (&Op::Const(by), Op::Phi(inputs)) = (&f.inst(by).op, &f.inst(i).op) else { continue };
                if f.ty(v) != Ty::I64 || by <= 9 || !f.blocks[l.head as usize].contains(&i) || inputs.len() != 2 {
                    continue;
                }
                let of = |b: u32| inputs.iter().find(|x| x.0.0 == b).map(|x| x.1);
                let (Some(start), Some(next)) = (of(pre), of(latch)) else { continue };
                let Op::Bin(Bin::Add, a, step) = f.inst(next).op else { continue };
                let Op::Const(step) = f.inst(step).op else { continue };
                if a != i {
                    continue;
                }
                let new = match made.iter().find(|x| (x.0, x.1) == (i, by)) {
                    Some(x) => x.2,
                    None if made.len() == 3 => continue,
                    None => {
                        let put = |f: &mut Function, b: u32, ops: [Op; 2]| {
                            let at = f.blocks[b as usize].len() - 1;
                            for (k, op) in ops.into_iter().enumerate() {
                                f.blocks[b as usize].insert(at + k, Value(f.insts.len() as u32));
                                f.insts.push(Inst { op, ty: Some(Ty::I64) });
                            }
                            Value(f.insts.len() as u32 - 1)
                        };
                        let k = Value(f.insts.len() as u32);
                        let first = put(f, pre, [Op::Const(by), Op::Bin(Bin::Mul, start, k)]);
                        let new = Value(f.insts.len() as u32);
                        f.insts.push(Inst { op: Op::Undef, ty: Some(Ty::I64) });
                        f.blocks[l.head as usize].insert(0, new);
                        let k = Value(f.insts.len() as u32);
                        let next = put(f, latch, [Op::Const(by.wrapping_mul(step)), Op::Bin(Bin::Add, new, k)]);
                        f.insts[new.idx()].op = Op::Phi(vec![(Block(pre), first), (Block(latch), next)]);
                        made.push((i, by, new));
                        new
                    }
                };
                // A sum with nothing, for the simplifier to take away.
                let zero = Value(f.insts.len() as u32);
                f.insts.push(Inst { op: Op::Const(0), ty: Some(Ty::I64) });
                f.insts[v.idx()].op = Op::Bin(Bin::Add, new, zero);
                let at = f.blocks[b as usize].iter().position(|&x| x == v).unwrap();
                f.blocks[b as usize].insert(at, zero);
                any = true;
            }
        }
    }
    any
}

/// `while a { b }` becomes `if a { loop { b; if !a { break } } }`.
fn rotate(f: &mut Function, s: &Shape, l: &Loop) -> bool {
    let h = l.head;
    let inside = |b: u32| l.blocks.binary_search_by_key(&s.g.rpo[b as usize], |x| s.g.rpo[*x as usize]).is_ok();
    let Op::CondBr { t, f: e, .. } = *last(f, h) else { return false };
    if inside(t.0) == inside(e.0) || l.latches.contains(&h) || t.0 == h || e.0 == h {
        return false;
    }
    // Those that end with a test already are fine.
    for &b in &l.latches {
        let mut leaves = false;
        last(f, b).for_each_successor(|x| leaves |= !inside(x.0));
        if leaves {
            return false;
        }
    }
    if weight(f, h).is_none_or(|n| n > MAX_TEST) || f.blocks[h as usize].iter().any(|&v| matches!(f.inst(v).op, Op::Store { .. } | Op::Mark { .. })) {
        return false;
    }
    let c = copy(f, h, &l.latches, None);
    join(f, &[c]);
    true
}

/// Gives each loop a block in front that leads nowhere else.
pub fn entries(f: &mut Function, s: &Shape) -> bool {
    let mut any = false;
    for l in &s.loops {
        let h = Block(l.head);
        let from: Vec<u32> = s.g.preds(l.head).iter().copied().filter(|p| !l.latches.contains(p)).collect();
        if let [p] = from[..]
            && matches!(last(f, p), Op::Br(_))
        {
            continue;
        }
        let new = f.new_block();
        for k in 0..f.blocks[h.idx()].len() {
            let v = f.blocks[h.idx()][k];
            let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { break };
            let (stay, go): (Vec<_>, Vec<_>) = std::mem::take(inputs).into_iter().partition(|i| l.latches.contains(&i.0.0));
            *inputs = stay;
            let ty = f.insts[v.idx()].ty;
            let x = if let [one] = go[..] { one.1 } else { f.push(new, Op::Phi(go), ty) };
            let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { unreachable!() };
            inputs.push((new, x));
        }
        f.push(new, Op::Br(h), None);
        for p in from {
            let end = *f.blocks[p as usize].last().unwrap();
            f.insts[end.idx()].op.for_each_successor_mut(|x| {
                if *x == h {
                    *x = new
                }
            });
        }
        any = true;
    }
    any
}

/// The start of an address and what is added to it.
pub fn place(f: &Function, p: Value) -> (Value, i64) {
    match f.inst(p).op {
        Op::Bin(Bin::Add, b, k) if let Op::Const(k) = f.inst(k).op => (b, k as i64),
        _ => (p, 0),
    }
}

/// A part of memory: where, and how many bytes if that is known.
pub type Part = ((Value, i64), Option<u64>);

/// Whether two parts of memory may share a byte.
pub fn meets(f: &Function, locals: &Locals, a: Part, b: Part) -> bool {
    if a.0.0 == b.0.0 {
        let before = |x: Part, y: Part| x.1.is_some_and(|n| x.0.1.saturating_add_unsigned(n) <= y.0.1);
        return !before(a, b) && !before(b, a);
    }
    same_object(f, &locals.root, |l| locals.kinds[l as usize] != SHARED, a.0.0, b.0.0)
}

/// What a loop does with memory.
struct Effects {
    writes: Vec<(Value, Part)>,
    reads: Vec<(Value, Part)>,
    /// Calls and the like, which may use everything that is not private.
    calls: bool,
    /// What these get.
    args: Vec<Value>,
    /// Calls after which the code for panics may run.
    pads: bool,
}
impl Effects {
    /// Whether the calls may use what is at an address.
    fn sees(&self, f: &Function, locals: &Locals, base: Value) -> bool {
        self.calls && sees(f, &locals.kinds, &locals.root, &self.args, base)
    }
}

fn effects(f: &Function, l: &Loop) -> Effects {
    let mut e = Effects { writes: vec![], reads: vec![], calls: false, args: vec![], pads: false };
    let size = |n: Value| if let Op::Const(n) = f.inst(n).op { Some(n) } else { None };
    for &v in l.blocks.iter().flat_map(|&b| &f.blocks[b as usize]) {
        match f.inst(v).op {
            Op::Load(p) => e.reads.push((v, (place(f, p), Some(f.ty(v).size() as u64)))),
            Op::Store { ptr, val } => e.writes.push((v, (place(f, ptr), Some(f.ty(val).size() as u64)))),
            Op::MemCopy { dst, src, len } | Op::MemMove { dst, src, len } => {
                e.reads.push((v, (place(f, src), size(len))));
                e.writes.push((v, (place(f, dst), size(len))));
            }
            Op::MemSet { dst, len, .. } => e.writes.push((v, (place(f, dst), size(len)))),
            Op::Mark { ptr, .. } => e.writes.push((v, (place(f, ptr), Some(1)))),
            Op::NonZero(_) => {}
            Op::Call { pad, ref args, .. } => {
                (e.calls, e.pads) = (true, e.pads | (pad != 0));
                e.args.extend(args);
            }
            ref op if op.has_effect() && !op.is_terminator() => (e.calls, e.pads) = (true, true),
            Op::Suspend { .. } => (e.calls, e.pads) = (true, true),
            _ => {}
        }
    }
    e
}

/// The blocks of a loop that are certain to run once it is entered.
fn certain(f: &Function, s: &Shape, l: &Loop, inside: &[bool]) -> Vec<u32> {
    let mut ends = l.latches.clone();
    for &b in &l.blocks {
        let mut leaves = false;
        let op = last(f, b);
        op.for_each_successor(|x| leaves |= !inside[x.idx()]);
        if leaves || matches!(op, Op::Ret(_) | Op::Unreachable | Op::Resume(_)) {
            ends.push(b);
        }
    }
    l.blocks.iter().copied().filter(|&b| ends.iter().all(|&e| s.holds(b, e))).collect()
}

pub fn front(s: &Shape, l: &Loop) -> Option<u32> {
    let mut from = s.g.preds(l.head).iter().copied().filter(|p| !l.latches.contains(p));
    from.next().filter(|_| from.next().is_none())
}

/// Whether so many bytes are inside of a local variable.
pub fn in_local(f: &Function, (base, at): (Value, i64), n: u64) -> bool {
    matches!(f.inst(base).op, Op::Alloca { size, .. } if at >= 0 && at as u64 + n <= size)
}

/// `(a + i) + b`, where only `i` changes in the loop, becomes `(a + b) + i`, with the first sum in
/// front of the loop.
fn regroup(f: &mut Function, s: &Shape) -> bool {
    let mut uses = vec![0u32; f.insts.len()];
    let mut def = vec![NONE; f.insts.len()];
    for &b in &s.g.order {
        for &v in &f.blocks[b as usize] {
            def[v.idx()] = b;
            // What is only said about a value does not need it.
            if !matches!(f.inst(v).op, Op::NonZero(_)) {
                f.inst(v).op.for_each_operand(|x| uses[x.idx()] += 1);
            }
        }
    }
    let mut inside = vec![false; f.blocks.len()];
    let mut any = false;
    for l in &s.loops {
        let Some(pre) = front(s, l) else { continue };
        l.blocks.iter().for_each(|&b| inside[b as usize] = true);
        for &b in &l.blocks {
            for k in 0..f.blocks[b as usize].len() {
                let v = f.blocks[b as usize][k];
                let Op::Bin(Bin::Add, x, y) = f.inst(v).op else { continue };
                if f.ty(v) != Ty::I64 {
                    continue;
                }
                let moves = |v: Value| def[v.idx()] != NONE && inside[def[v.idx()] as usize];
                let is_const = |v: Value| matches!(f.inst(v).op, Op::Const(_));
                let (sum, c) = match (moves(x), moves(y)) {
                    (true, false) => (x, y),
                    (false, true) => (y, x),
                    _ => continue,
                };
                let Op::Bin(Bin::Add, p, q) = f.inst(sum).op else { continue };
                let (a, i) = match (moves(p), moves(q)) {
                    (true, false) => (q, p),
                    (false, true) => (p, q),
                    _ => continue,
                };
                if uses[sum.idx()] != 1 || is_const(a) || is_const(c) {
                    continue;
                }
                let both = Value(f.insts.len() as u32);
                f.insts.push(Inst { op: Op::Bin(Bin::Add, a, c), ty: Some(Ty::I64) });
                f.insts[v.idx()].op = Op::Bin(Bin::Add, both, i);
                let to = &mut f.blocks[pre as usize];
                to.insert(to.len() - 1, both);
                def.push(pre);
                uses.push(1);
                uses[sum.idx()] = 0;
                uses[i.idx()] += 1;
                any = true;
            }
        }
        l.blocks.iter().for_each(|&b| inside[b as usize] = false);
    }
    any
}

/// Moves what never changes in front of the loops.
fn hoist(f: &mut Function, s: &Shape, m: &Module) -> bool {
    let locals = escapes(f, &s.g, m);
    let mut def = vec![NONE; f.insts.len()];
    for &b in &s.g.order {
        f.blocks[b as usize].iter().for_each(|v| def[v.idx()] = b);
    }
    let mut inside = vec![false; f.blocks.len()];
    let mut any = false;
    for l in &s.loops {
        let Some(pre) = front(s, l) else { continue };
        l.blocks.iter().for_each(|&b| inside[b as usize] = true);
        let e = effects(f, l);
        let runs = certain(f, s, l, &inside);
        let mut moved = vec![];
        for &b in &l.blocks {
            let mut list = std::mem::take(&mut f.blocks[b as usize]);
            list.retain(|&v| {
                let mut fixed = true;
                f.inst(v).op.for_each_operand(|x| fixed &= def[x.idx()] == NONE || !inside[def[x.idx()] as usize]);
                if !fixed {
                    return true;
                }
                let good = match f.inst(v).op {
                    // Comparing is part of a branch.
                    Op::Bin(op, ..) => !matches!(op, Bin::SDiv | Bin::UDiv | Bin::SRem | Bin::URem),
                    Op::Un(..) | Op::Select { .. } => true,
                    Op::Vec { code, a, .. } => code.is_common() && f.ty(a) != Ty::V256 && f.ty(v) != Ty::V256,
                    Op::Load(p) => {
                        let part = (place(f, p), Some(f.ty(v).size() as u64));
                        !e.sees(f, &locals, part.0.0)
                            && !e.writes.iter().any(|w| meets(f, &locals, w.1, part))
                            && (in_local(f, part.0, part.1.unwrap()) || !e.calls && runs.contains(&b))
                    }
                    _ => false,
                };
                if good {
                    def[v.idx()] = pre;
                    moved.push(v);
                }
                !good
            });
            f.blocks[b as usize] = list;
        }
        any |= !moved.is_empty();
        let to = &mut f.blocks[pre as usize];
        let end = to.len() - 1;
        to.splice(end..end, moved);
        l.blocks.iter().for_each(|&b| inside[b as usize] = false);
    }
    any
}

/// Keeps memory that only the loop uses in registers while it runs.
fn keep(f: &mut Function, mut s: Shape, m: &Module) -> bool {
    let mut any = false;
    let mut subst = Subst::new(f.insts.len());
    // Which locals others may see; found out again after a change.
    let mut known: Option<Locals> = None;
    let mut next = 0;
    // A change below finds the loops again, and that may be fewer.
    while let Some(l) = s.loops.get(next) {
        next += 1;
        let Some(pre) = front(&s, l) else { continue };
        let e = effects(f, l);
        // Something is won only if a place is written and read.
        if e.reads.is_empty() || !e.writes.iter().any(|w| matches!(f.inst(w.0).op, Op::Store { .. }) && e.reads.iter().any(|r| r.1.0 == w.1.0)) {
            continue;
        }
        let locals = &*known.get_or_insert_with(|| escapes(f, &s.g, m));
        let kinds = &locals.kinds;
        let mut inside = vec![false; f.blocks.len()];
        l.blocks.iter().for_each(|&b| inside[b as usize] = true);
        let runs = certain(f, &s, l, &inside);
        let mut def = vec![false; f.insts.len()];
        l.blocks.iter().flat_map(|&b| &f.blocks[b as usize]).for_each(|v| def[v.idx()] = true);
        let is_plain = |v: Value| matches!(f.inst(v).op, Op::Store { .. });
        let type_of = |v: Value| if let Op::Store { val, .. } = f.inst(v).op { f.ty(val) } else { f.ty(v) };
        let mut chosen: Vec<((Value, i64), Ty, Value)> = vec![];
        // Those of them that other loads may read, so that their stores stay.
        let mut shared: Vec<(Value, i64)> = vec![];
        for &(w, part) in e.writes.iter().filter(|w| is_plain(w.0)) {
            let (base, _) = part.0;
            if chosen.len() == MAX_KEPT {
                break;
            }
            if def[base.idx()] || chosen.iter().any(|c| c.0 == part.0) || e.sees(f, locals, base) || e.pads && kinds[base.idx()] != PRIVATE {
                continue;
            }
            let ty = type_of(w);
            let same = |x: &(Value, Part)| x.1.0 == part.0 && matches!(f.inst(x.0).op, Op::Store { .. } | Op::Load(_)) && type_of(x.0) == ty;
            let apart = |x: &(Value, Part)| same(x) || !meets(f, locals, x.1, part);
            if !e.writes.iter().all(apart) {
                continue;
            }
            let is_shared = !e.reads.iter().all(apart);
            // The same place read as another type: that load could not be replaced.
            if is_shared && e.reads.iter().any(|x| !same(x) && x.1.0 == part.0 && matches!(f.inst(x.0).op, Op::Load(_))) {
                continue;
            }
            let block_of = |v: Value| l.blocks.iter().copied().find(|&b| f.blocks[b as usize].contains(&v)).unwrap();
            if !in_local(f, part.0, part.1.unwrap()) && !e.writes.iter().any(|x| same(x) && runs.contains(&block_of(x.0))) {
                continue;
            }
            // Something is won only if it is read there, or written more than once.
            if !e.reads.iter().any(same) {
                continue;
            }
            let Op::Store { ptr, .. } = f.inst(w).op else { unreachable!() };
            if is_shared {
                shared.push(part.0);
            }
            chosen.push((part.0, ty, ptr));
        }
        if chosen.is_empty() {
            continue;
        }
        any = true;
        let blocks = l.blocks.clone();
        // Blocks where the loop has ended, with no other way to them.
        let mut exits: Vec<u32> = vec![];
        for &b in &blocks {
            last(f, b).for_each_successor(|x| {
                if !inside[x.idx()] && !exits.contains(&x.0) {
                    exits.push(x.0)
                }
            });
        }
        let mut split = false;
        for x in &mut exits {
            if s.g.preds(*x).iter().all(|&p| inside[p as usize]) {
                continue;
            }
            let (to, new) = (Block(*x), f.new_block());
            for k in 0..f.blocks[to.idx()].len() {
                let v = f.blocks[to.idx()][k];
                let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { break };
                let (go, stay): (Vec<_>, Vec<_>) = std::mem::take(inputs).into_iter().partition(|i| inside[i.0.idx()]);
                *inputs = stay;
                let ty = f.insts[v.idx()].ty;
                let y = if let [one] = go[..] { one.1 } else { f.push(new, Op::Phi(go), ty) };
                let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { unreachable!() };
                inputs.push((new, y));
            }
            f.push(new, Op::Br(to), None);
            for &b in &blocks {
                let end = *f.blocks[b as usize].last().unwrap();
                f.insts[end.idx()].op.for_each_successor_mut(|y| {
                    if *y == to {
                        *y = new
                    }
                });
            }
            *x = new.0;
            split = true;
        }
        let g = if split { Graph::new(f) } else { s.g };
        for (at, ty, _) in chosen {
            let address = |f: &mut Function, list: &mut Vec<Value>| {
                if at.1 == 0 {
                    return at.0;
                }
                let k = Value(f.insts.len() as u32);
                f.insts.push(Inst { op: Op::Const(at.1 as u64), ty: Some(Ty::I64) });
                f.insts.push(Inst { op: Op::Bin(Bin::Add, at.0, k), ty: Some(Ty::I64) });
                list.extend([k, Value(k.0 + 1)]);
                Value(k.0 + 1)
            };
            let mut list = vec![];
            let p = address(f, &mut list);
            let first = Value(f.insts.len() as u32);
            f.insts.push(Inst { op: Op::Load(p), ty: Some(ty) });
            list.push(first);
            let to = &mut f.blocks[pre as usize];
            let end = to.len() - 1;
            to.splice(end..end, list);
            let mut j = Join { g: &g, ty, end: Map::default(), start: Map::default() };
            j.end.insert(pre, first);
            let mut loads = vec![];
            for &b in &blocks {
                let mut now = None;
                let old = std::mem::take(&mut f.blocks[b as usize]);
                let mut kept = Vec::with_capacity(old.len());
                for v in old {
                    match f.inst(v).op {
                        Op::Store { ptr, val } if place(f, ptr) == at => {
                            now = Some(val);
                            if shared.contains(&at) {
                                kept.push(v);
                            }
                        }
                        Op::Load(ptr) if place(f, ptr) == at => match now {
                            Some(x) => subst.set(v, x),
                            None => loads.push((b, v)),
                        },
                        _ => kept.push(v),
                    }
                }
                f.blocks[b as usize] = kept;
                if let Some(x) = now {
                    j.end.insert(b, x);
                }
            }
            for (b, v) in loads {
                let x = j.at_start(f, b);
                subst.set(v, x);
            }
            for &x in exits.iter().filter(|_| !shared.contains(&at)) {
                if matches!(last(f, x), Op::Unreachable) && f.blocks[x as usize].len() == 1 {
                    continue;
                }
                let val = j.at_start(f, x);
                let mut list = vec![];
                let ptr = address(f, &mut list);
                list.push(Value(f.insts.len() as u32));
                f.insts.push(Inst { op: Op::Store { ptr, val }, ty: None });
                let to = &mut f.blocks[x as usize];
                let k = to.iter().take_while(|v| matches!(f.insts[v.idx()].op, Op::Phi(_))).count();
                to.splice(k..k, list);
            }
            // The next one, and loops around this one, see what is left.
            for i in &mut f.insts {
                i.op.for_each_operand_mut(|x| *x = subst.find(*x));
            }
        }
        known = None;
        s = Shape::new(f);
    }
    any
}

/// `next = i + 1` at the top of a loop moves behind the last use of `i`, so that both can have the
/// same register. Nothing gets simpler by it, so this comes last.
pub fn sink(f: &mut Function) {
    if f.blocks.len() > MAX_BLOCKS || !has_loop(f) {
        return;
    }
    let s = Shape::new(f);
    // What is added, and the block that goes back.
    let mut found: Vec<(Value, u32)> = vec![];
    for l in &s.loops {
        let [latch] = l.latches[..] else { continue };
        for &p in &f.blocks[l.head as usize] {
            let Op::Phi(inputs) = &f.inst(p).op else { break };
            let Some(&(_, n)) = inputs.iter().find(|i| i.0.0 == latch) else { continue };
            if matches!(f.inst(n).op, Op::Bin(Bin::Add, x, k) if x == p && matches!(f.inst(k).op, Op::Const(_))) {
                found.push((n, latch));
            }
        }
    }
    if found.is_empty() {
        return;
    }
    // For each value which of these it is, and 0 for the others.
    let mut which = vec![0u32; f.insts.len()];
    for (k, x) in found.iter().enumerate() {
        which[x.0.idx()] = k as u32 + 1;
    }
    let (mut good, mut home) = (vec![true; found.len()], vec![NONE; found.len()]);
    for &b in &s.g.order {
        for &v in &f.blocks[b as usize] {
            if which[v.idx()] != 0 {
                home[which[v.idx()] as usize - 1] = b;
            }
            // Other uses are in the block that goes back, or come after it. A phi reads its input at
            // the end of the block that it comes from.
            let mut used = |x: Value, at: u32| {
                let k = which[x.idx()];
                if k != 0 {
                    let latch = found[k as usize - 1].1;
                    good[k as usize - 1] &= at == latch || s.holds(latch, at);
                }
            };
            match &f.inst(v).op {
                Op::Phi(inputs) => inputs.iter().for_each(|i| used(i.1, i.0.0)),
                op => op.for_each_operand(|x| used(x, b)),
            }
        }
    }
    for (k, &(n, latch)) in found.iter().enumerate() {
        if !good[k] || home[k] == NONE {
            continue;
        }
        f.blocks[home[k] as usize].retain(|&v| v != n);
        let list = &mut f.blocks[latch as usize];
        let uses = |v: Value| {
            let mut u = false;
            f.insts[v.idx()].op.for_each_operand(|x| u |= x == n);
            u
        };
        let at = list.iter().position(|&v| !matches!(f.insts[v.idx()].op, Op::Phi(_)) && uses(v)).unwrap_or(list.len() - 1);
        list.insert(at, n);
    }
}
