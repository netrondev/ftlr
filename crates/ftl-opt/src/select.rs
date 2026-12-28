//! If-conversion, after FTLC's `ir/ifconvert.cpp`: `if c { x } else { y }` without a jump, which the
//! processor cannot guess when it sorts or searches.

use crate::cfg::{Graph, last};
use ftl_ir::*;

/// Instructions that then always run, and values that are chosen.
const MAX_ARM: usize = 2;
const MAX_SELECTS: usize = 2;

/// Whether the block does nothing but a little arithmetic and goes on to one other.
fn arm(f: &Function, g: &Graph, b: Block) -> Option<Block> {
    let list = &f.blocks[b.idx()];
    let &Op::Br(to) = last(f, b.0) else { return None };
    if g.preds(b.0).len() != 1 || list.len() > 2 * MAX_ARM + 1 {
        return None;
    }
    let mut n = 0;
    for &v in &list[..list.len() - 1] {
        match f.inst(v).op {
            Op::Const(_) | Op::Undef => {}
            Op::Bin(Bin::Add | Bin::Sub | Bin::And | Bin::Or | Bin::Xor | Bin::Shl | Bin::Shr | Bin::Sar, ..) if !f.ty(v).is_float() => n += 1,
            Op::Conv(..) | Op::Cmp(..) if !f.ty(v).is_float() && !f.ty(v).is_wide() => n += 1,
            _ => return None,
        }
    }
    (n <= MAX_ARM && to != b).then_some(to)
}

/// `if a { if b { x } else { y } } else { y }` becomes `if a & b { x } else { y }`, if `b` costs
/// next to nothing.
fn merge_tests(f: &mut Function, g: &Graph) -> bool {
    let mut any = false;
    for &b in g.order.iter().rev() {
        let Op::CondBr { cond: c1, t, f: e } = *last(f, b) else { continue };
        if t == e || !matches!(f.inst(c1).op, Op::Cmp(..) | Op::Bin(..)) || !is_test(f, c1, 3) {
            continue;
        }
        for (second, common) in [(t, e), (e, t)] {
            let Op::CondBr { cond: c2, t: t2, f: e2 } = *last(f, second.0) else { continue };
            if second.0 == b || g.preds(second.0).len() != 1 || t2 == e2 || t2 == second || e2 == second || !is_test(f, c2, 3) {
                continue;
            }
            let other = if t2 == common {
                e2
            } else if e2 == common {
                t2
            } else {
                continue;
            };
            if other.0 == b || common.0 == b {
                continue;
            }
            let list = &f.blocks[second.idx()];
            let mut n = 0;
            let cheap = list[..list.len() - 1].iter().all(|&v| match f.inst(v).op {
                Op::Const(_) => true,
                Op::Bin(Bin::Add | Bin::Sub | Bin::And | Bin::Or | Bin::Xor, ..) | Op::Cmp(..) | Op::Conv(..) if !f.ty(v).is_float() && !f.ty(v).is_wide() => {
                    n += 1;
                    true
                }
                _ => false,
            });
            let agree = f.blocks[common.idx()].iter().map(|&v| &f.inst(v).op).take_while(|o| matches!(o, Op::Phi(_))).all(|o| {
                let Op::Phi(i) = o else { unreachable!() };
                let of = |b: u32| i.iter().find(|i| i.0.0 == b).map(|i| i.1);
                of(b) == of(second.0)
            });
            if !cheap || n > 2 || !agree {
                continue;
            }
            f.blocks[b as usize].pop();
            let mut list = std::mem::take(&mut f.blocks[second.idx()]);
            let end = list.pop().unwrap();
            f.blocks[b as usize].append(&mut list);
            f.insts[end.idx()].op = Op::Unreachable;
            f.blocks[second.idx()].push(end);
            let not = |f: &mut Function, c: Value, yes: bool| {
                if yes {
                    return c;
                }
                let zero = f.push(Block(b), Op::Const(0), Some(Ty::I8));
                f.push(Block(b), Op::Cmp(Cmp::Eq, c, zero), Some(Ty::I8))
            };
            // Both have to hold to get to `other`.
            let x = not(f, c1, second == t);
            let y = not(f, c2, other == t2);
            let both = f.push(Block(b), Op::Bin(Bin::And, x, y), Some(Ty::I8));
            f.push(Block(b), Op::CondBr { cond: both, t: other, f: common }, None);
            for (to, gone) in [(common, true), (other, false)] {
                for k in 0..f.blocks[to.idx()].len() {
                    let v = f.blocks[to.idx()][k];
                    let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { break };
                    if gone {
                        inputs.retain(|i| i.0 != second);
                    } else {
                        inputs.iter_mut().filter(|i| i.0 == second).for_each(|i| i.0 = Block(b));
                    }
                }
            }
            any = true;
            break;
        }
    }
    if any {
        crate::cfg::clean(f);
    }
    any
}

fn is_test(f: &Function, v: Value, depth: u32) -> bool {
    match f.inst(v).op {
        Op::Cmp(..) => true,
        Op::Bin(Bin::And | Bin::Or, a, b) => depth > 0 && is_test(f, a, depth - 1) && is_test(f, b, depth - 1),
        _ => false,
    }
}

/// Whether what `v` is made of has `x` in it; through loads only if `loads`.
fn comes_from(f: &Function, v: Value, x: Value, loads: bool, depth: u32) -> bool {
    if v == x {
        return true;
    }
    let mut found = false;
    match &f.inst(v).op {
        Op::Load(p) => return loads && comes_from(f, *p, x, false, depth),
        op @ (Op::Bin(..) | Op::Conv(..) | Op::Cmp(..)) if depth > 0 => op.for_each_operand(|a| found |= comes_from(f, a, x, loads, depth - 1)),
        _ => {}
    }
    found
}
/// Whether a comparison is of something loaded from an address with `x` in it.
fn loaded_from(f: &Function, c: Value, x: Value, depth: u32) -> bool {
    match f.inst(c).op {
        Op::Load(p) => comes_from(f, p, x, false, 4),
        Op::Cmp(_, a, b) | Op::Bin(_, a, b) if depth > 0 => loaded_from(f, a, x, depth - 1) || loaded_from(f, b, x, depth - 1),
        _ => false,
    }
}
/// `if a[i] < a[best] { best = i }` in a loop. A new best one is rare, so the processor guesses
/// right; without a jump each round would wait for the load of the one before. In a binary search,
/// what is new comes from the old, and which half it is cannot be guessed.
fn finds_best(f: &Function, cond: Value, old: Value, new: Value, joined: Value) -> bool {
    let Op::Phi(inputs) = &f.inst(old).op else { return false };
    inputs.iter().any(|i| i.1 == joined) && loaded_from(f, cond, old, 3) && !comes_from(f, new, old, true, 4)
}

/// Tells whether anything changed.
pub fn convert(f: &mut Function) -> bool {
    if f.blocks.len() < 3 {
        return false;
    }
    let choice = |b: u32| matches!(last(f, b), Op::CondBr { .. });
    if !(0..f.blocks.len() as u32).any(choice) {
        return false;
    }
    let mut g = Graph::new(f);
    let mut any = merge_tests(f, &g);
    if any {
        g = Graph::new(f);
    }
    for &b in g.order.iter().rev() {
        let Op::CondBr { cond, t, f: e } = *last(f, b) else { continue };
        if t == e || t.0 == b || e.0 == b {
            continue;
        }
        let (x, y) = (arm(f, &g, t), arm(f, &g, e));
        // Both, or one of the ways goes straight to where they meet.
        let (to, arms) = match (x, y) {
            (Some(x), Some(y)) if x == y => (x, vec![t, e]),
            (Some(x), _) if x == e => (e, vec![t]),
            (_, Some(y)) if y == t => (t, vec![e]),
            _ => continue,
        };
        if to.0 == b || arms.contains(&to) {
            continue;
        }
        let from = |k: Block| if arms.contains(&k) { k } else { Block(b) };
        let (from_t, from_e) = (from(t), from(e));
        let phis: Vec<Value> = f.blocks[to.idx()].iter().copied().take_while(|&v| matches!(f.inst(v).op, Op::Phi(_))).collect();
        let mut picks = vec![];
        let mut n = 0;
        let good = phis.iter().all(|&p| {
            let Op::Phi(inputs) = &f.inst(p).op else { unreachable!() };
            let of = |b: Block| inputs.iter().find(|i| i.0 == b).map(|i| i.1);
            let (Some(x), Some(y)) = (of(from_t), of(from_e)) else { return false };
            let ty = f.ty(p);
            let is = |v: Value| match f.inst(v).op {
                Op::Const(_) => 1,
                Op::Undef => 2,
                _ => 0,
            };
            picks.push((x, y));
            if x == y || is(x) == 2 || is(y) == 2 {
                return true;
            }
            n += 1;
            // `None` or a pointer: whoever tests it next does better with the two ways.
            let is_option = ty.bits() > 8 && is(x) != is(y);
            n <= MAX_SELECTS && !ty.is_float() && !ty.is_wide() && !is_option && !finds_best(f, cond, x, y, p) && !finds_best(f, cond, y, x, p)
        });
        if !good || n == 0 && phis.is_empty() {
            continue;
        }
        any = true;
        f.blocks[b as usize].pop();
        for a in arms.iter() {
            let mut list = std::mem::take(&mut f.blocks[a.idx()]);
            let end = list.pop().unwrap();
            f.blocks[b as usize].append(&mut list);
            // Nothing leads there any more; the cleanup takes it away.
            f.insts[end.idx()].op = Op::Unreachable;
            f.blocks[a.idx()].push(end);
        }
        for (&p, (x, y)) in phis.iter().zip(picks) {
            let ty = f.ty(p);
            let v = match (&f.inst(x).op, &f.inst(y).op) {
                _ if x == y => x,
                (Op::Undef, _) => y,
                (_, Op::Undef) => x,
                _ => f.push(Block(b), Op::Select { cond, t: x, f: y }, Some(ty)),
            };
            let Op::Phi(inputs) = &mut f.insts[p.idx()].op else { unreachable!() };
            inputs.retain(|i| i.0 != from_t && i.0 != from_e);
            inputs.push((Block(b), v));
        }
        f.push(Block(b), Op::Br(to), None);
    }
    if any {
        crate::cfg::clean(f);
    }
    any
}
