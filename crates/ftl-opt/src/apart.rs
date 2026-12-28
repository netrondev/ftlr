//! Loops that use one place again and again while they write to others, of which nobody knows
//! whether they are the same: `for j in 0..n { q[i] += a[i][j] * p[j]; s[j] += r[i] * a[i][j] }`.
//!
//! LLVM knows it from `&mut`, C has to test, and so does this: if the places are apart, a copy of the
//! loop runs that keeps them in registers. Like behind a vectorized loop, the old one always does the
//! last round, so that all that comes after sees its values.

use crate::loops::{Loop, Shape, entries, front, meets, place};
use crate::simplify::{Locals, escapes};
use crate::util::Map;
use crate::vector::{Body, ending, steps};
use ftl_ir::*;

const MAX_BODY: usize = 60;
const MAX_CHECKS: usize = 8;
/// Fewer rounds are not worth the test.
const LEAST: u64 = 3;

/// Accesses that go through memory together: `base + phi * scale + from..to`.
struct Moving {
    base: Value,
    phi: Value,
    scale: i64,
    from: i64,
    to: i64,
    store: bool,
}
/// A place that is the same in each round.
struct Still {
    ptr: Value,
    ty: Ty,
    load: bool,
    store: bool,
}

struct Plan {
    head: u32,
    pre: u32,
    steps: Vec<(Value, Value, i64)>,
    end: (Value, Value, i64, Value, bool),
    moving: Vec<Moving>,
    still: Vec<Still>,
    /// Which of `still` has to be apart from which of `moving`, or of `still`.
    checks: Vec<(usize, usize)>,
    pairs: Vec<(usize, usize)>,
}

fn plan(f: &Function, s: &Shape, l: &Loop, locals: &mut Option<Locals>, m: &Module) -> Option<Plan> {
    let [head] = l.blocks[..] else { return None };
    let pre = front(s, l)?;
    let list = &f.blocks[head as usize];
    // Notes are no work.
    if list.iter().filter(|v| !matches!(f.inst(**v).op, Op::NonZero(_))).count() > MAX_BODY {
        return None;
    }
    let mut own = vec![false; f.insts.len()];
    list.iter().for_each(|v| own[v.idx()] = true);
    let steps = steps(f, list, head, pre);
    let b = Body { f, own: &own, steps: &steps };
    let (mut moving, mut still): (Vec<Moving>, Vec<Still>) = (vec![], vec![]);
    for &v in &list[..list.len() - 1] {
        let (ptr, ty, store) = match f.inst(v).op {
            Op::Load(p) => (p, f.ty(v), false),
            Op::Store { ptr, val } => (ptr, f.ty(val), true),
            Op::Phi(_)
            | Op::Const(_)
            | Op::SymAddr(_)
            | Op::NonZero(_)
            | Op::Bin(..)
            | Op::Un(..)
            | Op::Conv(..)
            | Op::Cmp(..)
            | Op::Ovf(..)
            | Op::Select { .. }
            | Op::Vec { .. } => continue,
            _ => return None,
        };
        if !own[ptr.idx()] {
            match still.iter_mut().find(|x| x.ptr == ptr) {
                Some(x) if x.ty != ty => return None,
                Some(x) => (x.load, x.store) = (x.load | !store, x.store | store),
                None => still.push(Still { ptr, ty, load: !store, store }),
            }
            continue;
        }
        let at = b.place(ptr)?;
        let (base, to) = (at.base?, at.off.checked_add(ty.size() as i64)?);
        match moving.iter_mut().find(|x| (x.base, x.phi, x.scale) == (base, at.phi, at.scale)) {
            Some(x) => (x.from, x.to, x.store) = (x.from.min(at.off), x.to.max(to), x.store | store),
            None => moving.push(Moving { base, phi: at.phi, scale: at.scale, from: at.off, to, store }),
        }
    }
    // Loads of what nothing in the loop writes were moved out of it before.
    if still.is_empty() || !still.iter().any(|x| x.store) && !moving.iter().any(|x| x.store) {
        return None;
    }
    let end = ending(f, &b, head)?;
    if comes_after(f, s, pre, end.1) {
        return None;
    }
    let locals = locals.get_or_insert_with(|| escapes(f, &s.g, m));
    let (mut checks, mut pairs) = (vec![], vec![]);
    for (i, x) in still.iter().enumerate() {
        let part = (place(f, x.ptr), Some(x.ty.size() as u64));
        for (k, y) in moving.iter().enumerate() {
            if (x.store || y.store) && meets(f, locals, part, ((y.base, 0), None)) {
                checks.push((i, k));
            }
        }
        for (k, y) in still.iter().enumerate().skip(i + 1) {
            let other = (place(f, y.ptr), Some(y.ty.size() as u64));
            if (x.store || y.store) && meets(f, locals, part, other) {
                if part.0.0 == other.0.0 {
                    return None;
                }
                pairs.push((i, k));
            }
        }
    }
    (checks.len() + pairs.len() <= MAX_CHECKS).then_some(Plan { head, pre, steps, end, moving, still, checks, pairs })
}

/// Whether a loop only does the rest of another one: it goes on where a loop of one block has
/// stopped. What was inlined has been through here before.
fn comes_after(f: &Function, s: &Shape, pre: u32, start: Value) -> bool {
    let is_loop = |b: u32| s.g.preds(b).contains(&b);
    let ends = |b: u32, v: Value| is_loop(b) && f.blocks[b as usize].contains(&v);
    match &f.inst(start).op {
        Op::Phi(inputs) if f.blocks[pre as usize].contains(&start) => {
            inputs.iter().any(|i| ends(i.0.0, i.1) || matches!(s.g.preds(i.0.0), &[q] if ends(q, i.1)))
        }
        _ => false,
    }
}

struct Out<'a> {
    f: &'a mut Function,
    at: Block,
}
impl Out<'_> {
    fn int(&mut self, k: i64) -> Value {
        self.f.push(self.at, Op::Const(k as u64), Some(Ty::I64))
    }
    fn bin(&mut self, o: Bin, a: Value, b: Value) -> Value {
        let ty = self.f.ty(a);
        self.f.push(self.at, Op::Bin(o, a, b), Some(ty))
    }
    fn plus(&mut self, a: Value, k: i64) -> Value {
        if k == 0 {
            return a;
        }
        let k = self.int(k);
        self.bin(Bin::Add, a, k)
    }
    fn times(&mut self, a: Value, k: i64) -> Value {
        if k == 1 {
            return a;
        }
        let k = self.int(k);
        self.bin(Bin::Mul, a, k)
    }
    fn test(&mut self, c: Cmp, a: Value, b: Value) -> Value {
        self.f.push(self.at, Op::Cmp(c, a, b), Some(Ty::I8))
    }
    /// Whether two ranges share no byte.
    fn apart(&mut self, a: (Value, Value), b: (Value, Value)) -> Value {
        let (x, y) = (self.test(Cmp::Ule, a.1, b.0), self.test(Cmp::Ule, b.1, a.0));
        self.bin(Bin::Or, x, y)
    }
}

fn build(f: &mut Function, p: &Plan) {
    let [check, fpre, body, fend, spre] = [(); 5].map(|_| f.new_block());
    let head = Block(p.head);
    let end = *f.blocks[p.pre as usize].last().unwrap();
    f.insts[end.idx()].op = Op::Br(check);

    let mut o = Out { f, at: check };
    let (counter, start, step, bound, less) = p.end;
    // A constant may have been made in the loop.
    let bound = match o.f.inst(bound).op {
        Op::Const(k) => o.int(k as i64),
        _ => bound,
    };
    let far = o.bin(Bin::Sub, bound, start);
    let count = if step == 1 {
        far
    } else {
        let by = o.int(step.trailing_zeros() as i64);
        o.bin(Bin::Shr, far, by)
    };
    let least = o.int(LEAST as i64);
    let mut good = o.test(Cmp::Ugt, count, least);
    if less {
        let c = o.test(Cmp::Ult, start, bound);
        good = o.bin(Bin::And, good, c);
    }
    // From the first byte to the one after the last, whichever way it goes.
    let rounds = o.plus(count, -1);
    let ranges: Vec<Option<(Value, Value)>> = p
        .moving
        .iter()
        .enumerate()
        .map(|(k, x)| {
            p.checks.iter().any(|c| c.1 == k).then(|| {
                let &(_, first, step) = p.steps.iter().find(|s| s.0 == x.phi).unwrap();
                let first = o.times(first, x.scale);
                let first = o.bin(Bin::Add, x.base, first);
                let way = x.scale.wrapping_mul(step);
                let far = o.times(rounds, way);
                let last = o.bin(Bin::Add, first, far);
                let (low, high) = if way > 0 { (first, last) } else { (last, first) };
                (o.plus(low, x.from), o.plus(high, x.to))
            })
        })
        .collect();
    let whole = |o: &mut Out, k: usize| (p.still[k].ptr, o.plus(p.still[k].ptr, p.still[k].ty.size() as i64));
    for &(i, k) in &p.checks {
        let x = whole(&mut o, i);
        let c = o.apart(x, ranges[k].unwrap());
        good = o.bin(Bin::And, good, c);
    }
    for &(i, k) in &p.pairs {
        let (x, y) = (whole(&mut o, i), whole(&mut o, k));
        let c = o.apart(x, y);
        good = o.bin(Bin::And, good, c);
    }
    o.f.push(check, Op::CondBr { cond: good, t: fpre, f: spre }, None);

    // The places in registers, and the copy of the loop, which ends one round earlier.
    o.at = fpre;
    let stop = o.plus(bound, -step);
    let first: Vec<Option<Value>> = p.still.iter().map(|x| x.load.then(|| o.f.push(fpre, Op::Load(x.ptr), Some(x.ty)))).collect();
    let mut now = first.clone();
    let phis: Vec<Option<Value>> = p.still.iter().map(|x| (x.load && x.store).then(|| o.f.push(body, Op::Phi(vec![]), Some(x.ty)))).collect();
    phis.iter().zip(&mut now).for_each(|(p, n)| *n = p.or(*n));
    let old = o.f.blocks[p.head as usize].clone();
    let mut new: Map<u32, Value> = Map::default();
    // Which of the new values change from round to round; the others are made in front.
    let mut changes: Map<u32, ()> = phis.iter().flatten().map(|v| (v.0, ())).collect();
    let mut starts = vec![];
    for &v in &old[..old.len() - 1] {
        let mut inst = o.f.inst(v).clone();
        let still = |ptr: Value| p.still.iter().position(|x| x.ptr == ptr);
        match inst.op {
            Op::Phi(ref inputs) => {
                let of = |b: u32| inputs.iter().find(|i| i.0.0 == b).unwrap().1;
                let (first, next) = (of(p.pre), of(p.head));
                let c = o.f.push(body, Op::Phi(vec![]), inst.ty);
                new.insert(v.0, c);
                changes.insert(c.0, ());
                starts.push((v, c, first, next));
                continue;
            }
            Op::Load(ptr) if let Some(k) = still(ptr) => {
                new.insert(v.0, now[k].unwrap());
                continue;
            }
            Op::Store { ptr, val } if let Some(k) = still(ptr) => {
                now[k] = Some(new.get(&val.0).copied().unwrap_or(val));
                continue;
            }
            _ => {}
        }
        inst.op.for_each_operand_mut(|x| *x = new.get(&x.0).copied().unwrap_or(*x));
        let mut fixed = !matches!(inst.op, Op::Load(_) | Op::Store { .. } | Op::NonZero(_));
        inst.op.for_each_operand(|x| fixed &= !changes.contains_key(&x.0));
        let c = o.f.push(if fixed { fpre } else { body }, inst.op, inst.ty);
        new.insert(v.0, c);
        if !fixed {
            changes.insert(c.0, ());
        }
    }
    o.f.push(fpre, Op::Br(body), None);
    o.at = body;
    let next = starts.iter().find(|x| x.0 == counter).unwrap().3;
    let on = o.test(Cmp::Ne, new[&next.0], stop);
    o.f.push(body, Op::CondBr { cond: on, t: body, f: fend }, None);
    for (phi, first, last) in phis.iter().zip(&first).zip(&now).filter_map(|((p, f), n)| Some(((*p)?, (*f)?, (*n)?))) {
        o.f.insts[phi.idx()].op = Op::Phi(vec![(fpre, first), (body, last)]);
    }
    for (x, v) in p.still.iter().zip(&now).filter(|x| x.0.store) {
        o.f.push(fend, Op::Store { ptr: x.ptr, val: v.unwrap() }, None);
    }
    o.f.push(fend, Op::Br(spre), None);
    for (phi, c, first, next) in starts {
        let next = new.get(&next.0).copied().unwrap_or(next);
        o.f.insts[c.idx()].op = Op::Phi(vec![(fpre, first), (body, next)]);
        let ty = o.f.ty(phi);
        let x = o.f.push(spre, Op::Phi(vec![(check, first), (fend, next)]), Some(ty));
        let Op::Phi(list) = &mut o.f.insts[phi.idx()].op else { unreachable!() };
        for i in list.iter_mut().filter(|i| i.0.0 == p.pre) {
            *i = (spre, x);
        }
    }
    o.f.push(spre, Op::Br(head), None);
}

/// Tells whether anything changed.
pub fn split(f: &mut Function, m: &Module) -> bool {
    let mut s = Shape::new(f);
    if !s.loops.iter().any(|l| l.blocks.len() == 1) {
        return false;
    }
    if entries(f, &s) {
        s = Shape::new(f);
    }
    let mut locals = None;
    let plans: Vec<Plan> = s.loops.iter().filter_map(|l| plan(f, &s, l, &mut locals, m)).collect();
    plans.iter().for_each(|p| build(f, p));
    !plans.is_empty()
}
