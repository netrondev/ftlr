//! Tests that a loop does again and again although their outcome never changes, in front of it.
//!
//! `for i in 0..n { a[k][i] = b[k][i] }` asks in each round whether `k` is inside of `a` and `b`. The
//! first round finds out, and if one of them fails, the loop never gets to its second. So all of them
//! are done in front, and if one fails, a copy of the first round up to the panic runs instead: what
//! it wrote before is still written. FTLC's `ir/unswitch.cpp` copies the whole loop.

use crate::cfg::last;
use crate::loops::{Loop, Shape, front};
use crate::simplify::cmp_not;
use crate::util::Map;
use ftl_ir::*;

/// What may be written twice.
const MAX_COPY: usize = 150;
const MAX_TESTS: usize = 16;

struct Plan {
    pre: u32,
    /// Blocks with a test, in order, and whether it must hold to go on.
    tests: Vec<(u32, bool)>,
    /// The start of the loop up to the last test, then the blocks for panics that it leads to.
    copy: Vec<u32>,
}

fn plan(f: &Function, s: &Shape, l: &Loop) -> Option<Plan> {
    let pre = front(s, l)?;
    let Op::Br(_) = *last(f, pre) else { return None };
    let inside = |b: u32| l.blocks.binary_search_by_key(&s.g.rpo[b as usize], |x| s.g.rpo[*x as usize]).is_ok();
    let mut made: Map<u32, ()> = Map::default();
    let candidates: Vec<(u32, bool, Value)> = l
        .blocks
        .iter()
        .filter_map(|&b| {
            let Op::CondBr { cond, t, f: e } = *last(f, b) else { return None };
            let stops = |x: Block| !inside(x.0) && *last(f, x.0) == Op::Unreachable && s.g.preds(x.0).iter().all(|&p| inside(p));
            let holds = if stops(e) && inside(t.0) {
                true
            } else if stops(t) && inside(e.0) {
                false
            } else {
                return None;
            };
            l.latches.iter().all(|&x| s.holds(b, x)).then_some((b, holds, cond))
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    l.blocks.iter().for_each(|&b| made.extend(f.blocks[b as usize].iter().map(|v| (v.0, ()))));
    let fixed = |v: Value| !made.contains_key(&v.0) || matches!(f.inst(v).op, Op::Const(_));
    let mut tests: Vec<(u32, bool)> =
        candidates.iter().filter(|x| fixed(x.2) || matches!(f.inst(x.2).op, Op::Cmp(_, a, b) if fixed(a) && fixed(b))).map(|x| (x.0, x.1)).collect();
    tests.truncate(MAX_TESTS);
    // As many of them as can be, from the first on.
    while let Some(&(end, _)) = tests.last() {
        if let Some(copy) = beginning(f, s, l, end, &inside) {
            return Some(Plan { pre, tests, copy });
        }
        tests.pop();
    }
    None
}

/// All blocks from the head of the loop to `end`, if they only lead to each other and to panics.
fn beginning(f: &Function, s: &Shape, l: &Loop, end: u32, inside: &dyn Fn(u32) -> bool) -> Option<Vec<u32>> {
    let mut list = vec![end];
    let mut k = 0;
    while let Some(&b) = list.get(k) {
        if b != l.head {
            for &p in s.g.preds(b) {
                if !list.contains(&p) {
                    list.push(p);
                }
            }
        }
        k += 1;
    }
    list.sort_by_key(|&b| s.g.rpo[b as usize]);
    if list[0] != l.head || l.latches.iter().any(|x| *x != end && list.contains(x)) {
        return None;
    }
    let mut stops = vec![];
    let (mut good, mut size) = (true, 0);
    for &b in &list {
        for &v in &f.blocks[b as usize] {
            size += !matches!(f.inst(v).op, Op::Phi(_) | Op::Const(_) | Op::SymAddr(_)) as usize;
            good &= !matches!(f.inst(v).op, Op::Alloca { .. } | Op::Param(_) | Op::Suspend { .. } | Op::Caught | Op::Raw { .. });
        }
        last(f, b).for_each_successor(|x| {
            if list.contains(&x.0) || b == end && inside(x.0) || stops.contains(&x.0) {
                return;
            }
            good &= !inside(x.0) && *last(f, x.0) == Op::Unreachable && s.g.preds(x.0).iter().all(|&p| inside(p));
            stops.push(x.0);
        });
    }
    list.extend(stops);
    (good && size <= MAX_COPY).then_some(list)
}

fn build(f: &mut Function, p: &Plan) {
    let (head, end) = (p.copy[0], p.tests[p.tests.len() - 1]);
    let at: Map<u32, Block> = p.copy.iter().map(|&b| (b, f.new_block())).collect();
    // In front: whether all of them go on.
    let br = f.blocks[p.pre as usize].pop().unwrap();
    let to = Block(p.pre);
    let mut all: Option<Value> = None;
    for &(b, holds) in &p.tests {
        let Op::CondBr { cond, .. } = *last(f, b) else { unreachable!() };
        let c = match f.inst(cond).op {
            Op::Cmp(op, x, y) if holds || cmp_not(op).is_some() => {
                let [x, y] = [x, y].map(|v| match f.inst(v).op {
                    Op::Const(k) => {
                        let ty = f.ty(v);
                        f.push(to, Op::Const(k), Some(ty))
                    }
                    _ => v,
                });
                f.push(to, Op::Cmp(if holds { op } else { cmp_not(op).unwrap() }, x, y), Some(Ty::I8))
            }
            _ => {
                let zero = f.push(to, Op::Const(0), Some(Ty::I8));
                f.push(to, Op::Cmp(if holds { Cmp::Ne } else { Cmp::Eq }, cond, zero), Some(Ty::I8))
            }
        };
        all = Some(match all {
            Some(a) => f.push(to, Op::Bin(Bin::And, a, c), Some(Ty::I8)),
            None => c,
        });
    }
    f.insts[br.idx()].op = Op::CondBr { cond: all.unwrap(), t: Block(head), f: at[&head] };
    f.blocks[p.pre as usize].push(br);

    // The first round, to the test that must fail if none before it did.
    let mut new: Map<u32, Value> = Map::default();
    let mut next = f.insts.len() as u32;
    for &b in &p.copy {
        for &v in &f.blocks[b as usize] {
            if b == head
                && let Op::Phi(inputs) = &f.inst(v).op
            {
                new.insert(v.0, inputs.iter().find(|x| x.0.0 == p.pre).unwrap().1);
                continue;
            }
            new.insert(v.0, Value(next));
            next += 1;
        }
    }
    for &b in &p.copy {
        for v in f.blocks[b as usize].clone() {
            let mut i = f.inst(v).clone();
            if let Op::Phi(inputs) = &mut i.op {
                if b == head {
                    continue;
                }
                // Those from behind the last test never come here.
                inputs.retain(|x| at.contains_key(&x.0.0));
                inputs.iter_mut().for_each(|x| x.0 = at[&x.0.0]);
            }
            i.op.for_each_operand_mut(|x| *x = new.get(&x.0).copied().unwrap_or(*x));
            if b == end.0
                && let Op::CondBr { t, f: e, .. } = i.op
            {
                i.op = Op::Br(if end.1 { e } else { t });
            }
            i.op.for_each_successor_mut(|x| *x = at[&x.0]);
            f.push(at[&b], i.op, i.ty);
        }
    }
    // In the loop they are settled.
    for &(b, holds) in &p.tests {
        let br = f.blocks[b as usize].pop().unwrap();
        let c = f.push(Block(b), Op::Const(holds as u64), Some(Ty::I8));
        let Op::CondBr { cond, .. } = &mut f.insts[br.idx()].op else { unreachable!() };
        *cond = c;
        f.blocks[b as usize].push(br);
    }
}

/// Tells whether anything changed; `cfg::clean` must follow then.
pub fn unswitch(f: &mut Function, s: &Shape) -> bool {
    // The shape of what is around a changed loop is another one now. Those next to it stay the same.
    let mut around = vec![false; f.blocks.len()];
    let mut any = false;
    for l in &s.loops {
        if around[l.head as usize] {
            continue;
        }
        if let Some(p) = plan(f, s, l) {
            build(f, &p);
            s.loops.iter().filter(|o| o.blocks.contains(&l.head)).for_each(|o| around[o.head as usize] = true);
            any = true;
        }
    }
    any
}
