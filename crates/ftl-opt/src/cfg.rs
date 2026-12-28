//! The control-flow graph: orders, dominators, and its cleanup (FTLC's `ir/cfg.cpp`).

use crate::util::Subst;
use ftl_ir::*;

pub const NONE: u32 = u32::MAX;

pub struct Graph {
    /// Reachable blocks in reverse postorder.
    pub order: Vec<u32>,
    /// Position of each block in `order`, or `NONE`.
    pub rpo: Vec<u32>,
    pred_at: Vec<u32>,
    pred: Vec<u32>,
}

pub fn last(f: &Function, b: u32) -> &Op {
    &f.inst(*f.blocks[b as usize].last().unwrap()).op
}

impl Graph {
    pub fn new(f: &Function) -> Graph {
        let n = f.blocks.len();
        let (mut order, mut rpo) = (Vec::with_capacity(n), vec![NONE; n]);
        let mut pred_at = vec![0u32; n + 1];
        let (mut open, mut todo) = (vec![(0u32, 0usize)], vec![]);
        rpo[0] = 0;
        last(f, 0).for_each_successor(|s| todo.push(s.0));
        while let Some(&(b, from)) = open.last() {
            if todo.len() == from {
                order.push(b);
                open.pop();
                continue;
            }
            let s = todo.pop().unwrap();
            if rpo[s as usize] == NONE {
                rpo[s as usize] = 0;
                open.push((s, todo.len()));
                last(f, s).for_each_successor(|s| todo.push(s.0));
            }
        }
        order.reverse();
        // One entry per predecessor block, however many edges it has.
        let mut seen = vec![NONE; n];
        let mut edges = vec![];
        for (k, &b) in order.iter().enumerate() {
            rpo[b as usize] = k as u32;
            last(f, b).for_each_successor(|s| {
                if std::mem::replace(&mut seen[s.idx()], b) != b {
                    pred_at[s.idx() + 1] += 1;
                    edges.push((b, s.0));
                }
            });
        }
        (0..n).for_each(|b| pred_at[b + 1] += pred_at[b]);
        let (mut pred, mut next) = (vec![0; edges.len()], pred_at.clone());
        for (b, s) in edges {
            pred[next[s as usize] as usize] = b;
            next[s as usize] += 1;
        }
        Graph { order, rpo, pred_at, pred }
    }
    pub fn preds(&self, b: u32) -> &[u32] {
        &self.pred[self.pred_at[b as usize] as usize..self.pred_at[b as usize + 1] as usize]
    }
    /// The immediate dominator of each block, as a position in `order`.
    pub fn dominators(&self) -> Vec<u32> {
        let mut idom = vec![NONE; self.order.len()];
        idom[0] = 0;
        let mut changed = true;
        while changed {
            changed = false;
            for (k, &b) in self.order.iter().enumerate().skip(1) {
                let mut d = NONE;
                for &p in self.preds(b) {
                    let mut x = self.rpo[p as usize];
                    if idom[x as usize] == NONE {
                        continue;
                    }
                    if d == NONE {
                        d = x;
                    }
                    while x != d {
                        if x > d { x = idom[x as usize] } else { d = idom[d as usize] }
                    }
                }
                changed |= idom[k] != d;
                idom[k] = d;
            }
        }
        idom
    }
}

/// Removes the inputs of `to`'s phis for the edge from `from`.
fn drop_edge(f: &mut Function, from: Block, to: Block) {
    for k in 0..f.blocks[to.idx()].len() {
        let v = f.blocks[to.idx()][k];
        let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { break };
        inputs.retain(|i| i.0 != from);
    }
}
fn has_phis(f: &Function, b: Block) -> bool {
    matches!(f.inst(f.blocks[b.idx()][0]).op, Op::Phi(_))
}

/// Takes the ways to blocks that are only `Unreachable` out of branches; tells whether there were any.
pub fn drop_undefined(f: &mut Function) -> bool {
    let gone: Vec<bool> = f.blocks.iter().map(|b| matches!(b[..], [v] if f.inst(v).op == Op::Unreachable)).collect();
    let mut any = false;
    if !gone.contains(&true) {
        return any;
    }
    for b in 0..f.blocks.len() {
        let Some(&end) = f.blocks[b].last() else { continue };
        let new = match &f.inst(end).op {
            Op::CondBr { t, f: e, .. } if gone[t.idx()] != gone[e.idx()] => Op::Br(if gone[t.idx()] { *e } else { *t }),
            Op::Switch { on, cases, default } if gone[default.idx()] || cases.iter().any(|c| gone[c.1.idx()]) => {
                let mut left: Vec<_> = cases.iter().copied().filter(|c| !gone[c.1.idx()]).collect();
                let default = if gone[default.idx()] { left.last().map(|c| c.1) } else { Some(*default) };
                let Some(default) = default else { continue };
                left.retain(|c| c.1 != default);
                if left.is_empty() { Op::Br(default) } else { Op::Switch { on: *on, cases: left.into(), default } }
            }
            _ => continue,
        };
        f.insts[end.idx()].op = new;
        any = true;
    }
    any
}

/// Folds branches with one outcome, forwards and merges blocks, and empties unreachable ones.
pub fn clean(f: &mut Function) {
    clean_for(f, false)
}
/// With `inlines`, what `inline` relies on stays: a first block that only leads to the next, and
/// blocks for panics that start by storing which one it is.
pub fn clean_for(f: &mut Function, inlines: bool) {
    let n = f.blocks.len();
    if n == 1 {
        return;
    }
    // Branches on constants, and those whose targets agree.
    for b in 0..n {
        let from = Block(b as u32);
        let Some(&end) = f.blocks[b].last() else { continue };
        let to = match f.inst(end).op {
            Op::CondBr { cond, t, f: e } => match f.inst(cond).op {
                _ if t == e => t,
                Op::Const(k) => {
                    if k as u8 != 0 {
                        t
                    } else {
                        e
                    }
                }
                Op::Undef => t,
                _ => continue,
            },
            Op::Switch { on, ref cases, default } => match f.inst(on).op {
                _ if cases.iter().all(|c| c.1 == default) => default,
                Op::Const(k) => {
                    let m = crate::util::mask(f.ty(on));
                    cases.iter().find(|c| (c.0 ^ k) & m == 0).map_or(default, |c| c.1)
                }
                _ => continue,
            },
            _ => continue,
        };
        let old = std::mem::replace(&mut f.insts[end.idx()].op, Op::Br(to));
        let mut lost = vec![];
        old.for_each_successor(|s| {
            if s != to && !lost.contains(&s) {
                lost.push(s)
            }
        });
        lost.into_iter().for_each(|s| drop_edge(f, from, s));
    }
    // Blocks that only jump on, to a block without phis.
    let mut forward: Vec<u32> = (0..n as u32).collect();
    for b in 1..n {
        if let [v] = f.blocks[b][..]
            && let Op::Br(to) = f.inst(v).op
            && !has_phis(f, to)
        {
            forward[b] = to.0;
        }
    }
    for b in 0..n {
        let mut to = b as u32;
        // A ring of empty blocks has no end; stop somewhere in it.
        for _ in 0..n {
            if forward[to as usize] == to {
                break;
            }
            to = forward[to as usize];
        }
        forward[b] = if forward[to as usize] == to { to } else { b as u32 };
    }
    for b in 0..n {
        let end = *f.blocks[b].last().unwrap();
        f.insts[end.idx()].op.for_each_successor_mut(|s| s.0 = forward[s.idx()]);
    }
    // Unreachable blocks, then chains of blocks with one way through.
    let g = Graph::new(f);
    if g.order.len() < n {
        for b in 0..n {
            if g.rpo[b] == NONE {
                f.blocks[b].clear();
            }
        }
        for b in 0..n {
            for k in 0..f.blocks[b].len() {
                let v = f.blocks[b][k];
                let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { break };
                inputs.retain(|i| g.rpo[i.0.idx()] != NONE);
            }
        }
    }
    let mut subst = Subst::new(f.insts.len());
    let mut merged: Vec<u32> = (0..n as u32).collect();
    let mut any = false;
    for &b in &g.order {
        if merged[b as usize] != b || inlines && (b == 0 || matches!(f.inst(f.blocks[b as usize][0]).op, Op::Caught)) {
            continue;
        }
        while let Op::Br(to) = *last(f, b) {
            if to.0 == b || to.0 == 0 || g.preds(to.0).len() != 1 {
                break;
            }
            let mut more = std::mem::take(&mut f.blocks[to.idx()]);
            let phis = more.iter().take_while(|v| matches!(f.inst(**v).op, Op::Phi(_))).count();
            for v in more.drain(..phis) {
                let Op::Phi(inputs) = &f.insts[v.idx()].op else { unreachable!() };
                subst.set(v, inputs[0].1);
            }
            f.blocks[b as usize].pop();
            f.blocks[b as usize].append(&mut more);
            merged[to.idx()] = b;
            any = true;
        }
    }
    // Leave no gaps: later passes walk all blocks.
    if any || g.order.len() < n {
        let mut number = vec![NONE; n];
        let mut blocks = Vec::with_capacity(n);
        for &b in &g.order {
            if merged[b as usize] == b {
                number[b as usize] = blocks.len() as u32;
                blocks.push(std::mem::take(&mut f.blocks[b as usize]));
            }
        }
        for b in &blocks {
            for &v in b {
                let op = &mut f.insts[v.idx()].op;
                op.for_each_operand_mut(|x| *x = subst.find(*x));
                op.for_each_successor_mut(|s| s.0 = number[s.idx()]);
                if let Op::Phi(inputs) = op {
                    inputs.iter_mut().for_each(|i| i.0.0 = number[merged[i.0.idx()] as usize]);
                }
            }
        }
        f.blocks = blocks;
    }
}
