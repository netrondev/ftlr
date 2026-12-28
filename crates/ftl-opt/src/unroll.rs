//! Loops with a few rounds, whose number is known, written out: after FTLC's `ir/unroll.cpp`.
//!
//! `for m in 0..5 { a[i][m] += b[m] }` becomes five lines. The places are known then, and with them
//! most of the tests of indexes, and small arrays can stay in registers.
//!
//! The rounds are written in front of the loop, which itself only keeps the last test and what
//! follows. So whoever uses a value after the loop still finds it where it was.

use crate::cfg::last;
use crate::loops::{Loop, Shape, has_loop, place};
use crate::util::{Map, mask, signed};
use ftl_ir::*;

const MAX_BLOCKS: usize = 1500;
const MAX_ROUNDS: usize = 8;
/// Of smaller numbers a vector holds more, so that a loop over them is best left to `vector`.
const MAX_SMALL: usize = 4;
/// What may remain of all rounds, for loops in others and for the outer ones, and what may be there
/// before the known part of it goes.
const MAX_KEPT: usize = 200;
const MAX_KEPT_OUTER: usize = 100;
const MAX_RAW: usize = 800;
const CALL: usize = 8;

struct Plan {
    /// The one way in, the block that decides whether to go on, and where to then.
    pre: u32,
    end: u32,
    stay: Block,
    /// Written once for each round: the loop, its head first, and the blocks for panics behind it.
    blocks: Vec<u32>,
    rounds: usize,
    /// Each phi of the head with its first value, and the one of the next round.
    phis: Vec<(Value, Value, Value)>,
    /// Other ways out, to blocks that stay as they are.
    ways: Vec<(u32, u32)>,
}

fn holds(op: Cmp, ty: Ty, a: u64, b: u64) -> Option<bool> {
    let (a, b) = (a & mask(ty), b & mask(ty));
    let (x, y) = (signed(ty, a), signed(ty, b));
    Some(match op {
        Cmp::Eq => a == b,
        Cmp::Ne => a != b,
        Cmp::Ult => a < b,
        Cmp::Ule => a <= b,
        Cmp::Ugt => a > b,
        Cmp::Uge => a >= b,
        Cmp::Slt => x < y,
        Cmp::Sle => x <= y,
        Cmp::Sgt => x > y,
        Cmp::Sge => x >= y,
        _ => return None,
    })
}

/// How often the test says to go on, before it says once to leave.
fn rounds(f: &Function, phis: &[(Value, Value, Value)], cond: Value, stays: bool) -> Option<usize> {
    let Op::Cmp(op, a, b) = f.inst(cond).op else { return None };
    let ty = f.ty(a);
    if ty.is_float() || ty.is_wide() {
        return None;
    }
    // A number, or a number of bytes behind something.
    let known = |v: Value| match f.inst(v).op {
        Op::Const(k) => (None, k as i64),
        _ => {
            let (base, at) = place(f, v);
            (Some(base), at)
        }
    };
    for (counts, x, limit) in [(true, a, b), (false, b, a)] {
        let (i, off) = place(f, x);
        let Some(&(_, start, next)) = phis.iter().find(|p| p.0 == i) else { continue };
        let (again, step) = place(f, next);
        let ((base, start), (other, limit)) = (known(start), known(limit));
        // Where the memory lies is not known: only whether two places in it are the same.
        if again != i || step == 0 || base != other || base.is_some() && !matches!(op, Cmp::Eq | Cmp::Ne) {
            continue;
        }
        let mut now = start.wrapping_add(off);
        for k in 0..=MAX_ROUNDS {
            let (x, y) = if counts { (now, limit) } else { (limit, now) };
            if holds(op, ty, x as u64, y as u64)? != stays {
                return Some(k);
            }
            now = now.wrapping_add(step);
        }
    }
    None
}

/// Whether writing the loop out is worth its size.
fn fits(f: &Function, s: &Shape, l: &Loop, p: &Plan) -> bool {
    let (mut kept, mut once, mut raw, mut small) = (0, 0, 0, false);
    // What only depends on the round is known once it is written out, and what does not depend on it
    // is only done in the first one, tests of indexes too.
    let mut changes: Map<u32, ()> = Map::default();
    l.blocks.iter().for_each(|&b| changes.extend(f.blocks[b as usize].iter().map(|v| (v.0, ()))));
    let mut known: Map<u32, ()> = p.phis.iter().filter(|x| matches!(f.inst(x.1).op, Op::Const(_)) && place(f, x.2).0 == x.0).map(|x| (x.0.0, ())).collect();
    for (k, &b) in p.blocks.iter().enumerate() {
        for &v in &f.blocks[b as usize] {
            let op = &f.inst(v).op;
            raw += 1;
            let mut all = matches!(op, Op::Bin(..) | Op::Cmp(..) | Op::Conv(..) | Op::Select { .. } | Op::Ovf(..) | Op::CondBr { .. } | Op::Switch { .. });
            op.for_each_operand(|x| all &= known.contains_key(&x.0) || matches!(f.inst(x).op, Op::Const(_)));
            if all {
                known.insert(v.0, ());
                continue;
            }
            let mut same = matches!(
                op,
                Op::Bin(..) | Op::Cmp(..) | Op::Conv(..) | Op::Select { .. } | Op::Ovf(..) | Op::Un(..) | Op::CondBr { .. } | Op::Const(_) | Op::SymAddr(_)
            );
            op.for_each_operand(|x| same &= !changes.contains_key(&x.0) || known.contains_key(&x.0));
            if same && k < l.blocks.len() {
                changes.remove(&v.0);
                once += !matches!(op, Op::Const(_) | Op::SymAddr(_)) as usize;
                continue;
            }
            // Those for panics are seldom left.
            if k >= l.blocks.len() {
                continue;
            }
            match op {
                Op::Alloca { .. } | Op::Param(_) | Op::Suspend { .. } | Op::Pads { .. } | Op::Caught | Op::Raw { .. } | Op::Ret(_) => return false,
                Op::Phi(_) | Op::Const(_) | Op::Undef | Op::SymAddr(_) | Op::NonZero(_) | Op::Mark { .. } | Op::Br(_) | Op::Hi(_) => {}
                Op::Call { .. } => kept += CALL,
                Op::Load(_) => {
                    small |= f.ty(v).size() < 8;
                    kept += 1;
                }
                Op::Store { val, .. } => {
                    small |= f.ty(*val).size() < 8;
                    kept += 1;
                }
                _ => kept += 1,
            }
        }
    }
    let inner = s.loops.iter().any(|o| o.head != l.head && o.blocks.contains(&l.head));
    let n = p.rounds.max(1);
    n <= if small { MAX_SMALL } else { MAX_ROUNDS } && once + kept * n <= if inner { MAX_KEPT } else { MAX_KEPT_OUTER } && raw * n <= MAX_RAW
}

fn plan(f: &Function, s: &Shape, l: &Loop) -> Option<Plan> {
    let &[latch] = &l.latches[..] else { return None };
    let pre = crate::loops::front(s, l)?;
    let inside = |b: u32| l.blocks.binary_search_by_key(&s.g.rpo[b as usize], |x| s.g.rpo[*x as usize]).is_ok();
    let mut phis = vec![];
    for &v in &f.blocks[l.head as usize] {
        let Op::Phi(inputs) = &f.inst(v).op else { break };
        let of = |b: u32| inputs.iter().find(|x| x.0.0 == b).map(|x| x.1);
        phis.push((v, of(pre)?, of(latch)?));
    }
    let (end, stay, exit, rounds) = l.blocks.iter().find_map(|&b| {
        let Op::CondBr { cond, t, f: e } = *last(f, b) else { return None };
        if inside(t.0) == inside(e.0) || !s.holds(b, latch) {
            return None;
        }
        let (stay, exit) = if inside(t.0) { (t, e) } else { (e, t) };
        Some((b, stay, exit, rounds(f, &phis, cond, stay == t)?))
    })?;
    let mut p = Plan { pre, end, stay, blocks: l.blocks.clone(), rounds, phis, ways: vec![] };
    for &b in &l.blocks {
        last(f, b).for_each_successor(|x| {
            if inside(x.0) || b == end && x == exit || p.blocks[l.blocks.len()..].contains(&x.0) || p.ways.contains(&(b, x.0)) {
                return;
            }
            if x != exit && *last(f, x.0) == Op::Unreachable && s.g.preds(x.0).iter().all(|&q| inside(q)) {
                p.blocks.push(x.0);
            } else {
                p.ways.push((b, x.0));
            }
        });
    }
    if !fits(f, s, l, &p) {
        return None;
    }
    // Behind another way out, nothing tells which round a value is from, unless a phi does there.
    if !p.ways.is_empty() {
        let mut made: Map<u32, ()> = Map::default();
        l.blocks.iter().for_each(|&b| made.extend(f.blocks[b as usize].iter().map(|v| (v.0, ()))));
        let last_only = s.g.preds(exit.0) == [end];
        let known = |b: u32| inside(b) || p.blocks.contains(&b) || last_only && s.holds(exit.0, b);
        for &b in s.g.order.iter().filter(|&&b| !known(b)) {
            for &v in &f.blocks[b as usize] {
                let mut good = true;
                match &f.inst(v).op {
                    Op::Phi(inputs) => inputs.iter().for_each(|x| good &= !made.contains_key(&x.1.0) || s.g.rpo[x.0.idx()] == crate::cfg::NONE || known(x.0.0)),
                    op => op.for_each_operand(|x| good &= !made.contains_key(&x.0)),
                }
                if !good {
                    return None;
                }
            }
        }
    }
    Some(p)
}

fn build(f: &mut Function, p: &Plan) {
    let head = p.blocks[0];
    let at: Map<u32, usize> = p.blocks.iter().enumerate().map(|(k, &b)| (b, k)).collect();
    let first = f.blocks.len() as u32;
    let block = |round: usize, k: usize| Block(first + (round * p.blocks.len() + k) as u32);
    (0..p.rounds * p.blocks.len()).for_each(|_| {
        f.new_block();
    });
    let latch = {
        let Op::Phi(inputs) = &f.inst(f.blocks[head as usize][0]).op else { unreachable!() };
        inputs.iter().find(|x| x.0.0 != p.pre).unwrap().0.0
    };
    let mut new: Map<u32, Value> = p.phis.iter().map(|x| (x.0.0, x.1)).collect();
    for round in 0..p.rounds {
        // Names for all of them first: phis of loops inside see values from further down.
        let mut next = f.insts.len() as u32;
        for &b in &p.blocks {
            for &v in f.blocks[b as usize].iter().skip(if b == head { p.phis.len() } else { 0 }) {
                new.insert(v.0, Value(next));
                next += 1;
            }
        }
        let of = |v: Value| new.get(&v.0).copied().unwrap_or(v);
        for (k, &b) in p.blocks.iter().enumerate() {
            let list: Vec<Value> = f.blocks[b as usize][if k == 0 { p.phis.len() } else { 0 }..].to_vec();
            for v in list {
                let mut i = f.inst(v).clone();
                i.op.for_each_operand_mut(|x| *x = of(*x));
                if let Op::Phi(inputs) = &mut i.op {
                    inputs.iter_mut().for_each(|x| x.0 = block(round, at[&x.0.0]));
                }
                if b == p.end && i.op.is_terminator() {
                    i.op = Op::Br(p.stay);
                }
                i.op.for_each_successor_mut(|x| {
                    if x.0 == head {
                        *x = if round + 1 < p.rounds { block(round + 1, 0) } else { *x };
                    } else if let Some(&k) = at.get(&x.0) {
                        *x = block(round, k);
                    }
                });
                f.push(block(round, k), i.op, i.ty);
            }
        }
        for &(b, to) in &p.ways {
            for k in 0..f.blocks[to as usize].len() {
                let v = f.blocks[to as usize][k];
                let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { break };
                let x = inputs.iter().find(|x| x.0.0 == b).unwrap().1;
                inputs.push((block(round, at[&b]), of(x)));
            }
        }
        let values: Vec<Value> = p.phis.iter().map(|x| of(x.2)).collect();
        p.phis.iter().zip(values).for_each(|(x, v)| {
            new.insert(x.0.0, v);
        });
    }
    if p.rounds > 0 {
        let end = *f.blocks[p.pre as usize].last().unwrap();
        f.insts[end.idx()].op.for_each_successor_mut(|x| {
            if x.0 == head {
                *x = block(0, 0)
            }
        });
        let from = block(p.rounds - 1, at[&latch]);
        for x in &p.phis {
            let Op::Phi(inputs) = &mut f.insts[x.0.idx()].op else { unreachable!() };
            *inputs.iter_mut().find(|i| i.0.0 == p.pre).unwrap() = (from, new[&x.0.0]);
        }
    }
    // The loop itself: it leaves now.
    let end = f.blocks[p.end as usize].pop().unwrap();
    let Op::CondBr { t, .. } = f.inst(end).op else { unreachable!() };
    let known = f.push(Block(p.end), Op::Const((t != p.stay) as u64), Some(Ty::I8));
    let Op::CondBr { cond, .. } = &mut f.insts[end.idx()].op else { unreachable!() };
    *cond = known;
    f.blocks[p.end as usize].push(end);
}

/// Tells whether anything changed.
pub fn unroll(f: &mut Function) -> bool {
    if f.blocks.len() > MAX_BLOCKS || !has_loop(f) {
        return false;
    }
    let s = Shape::new(f);
    let mut taken = vec![false; f.blocks.len()];
    let mut plans = vec![];
    for l in &s.loops {
        if l.blocks.iter().any(|&b| taken[b as usize]) {
            continue;
        }
        if let Some(p) = plan(f, &s, l).filter(|p| !p.blocks.iter().chain(p.ways.iter().map(|w| &w.1)).any(|&b| taken[b as usize])) {
            p.blocks.iter().chain(p.ways.iter().map(|w| &w.1)).for_each(|&b| taken[b as usize] = true);
            plans.push(p);
        }
    }
    plans.iter().for_each(|p| build(f, p));
    if !plans.is_empty() {
        crate::cfg::clean(f);
    }
    !plans.is_empty()
}
