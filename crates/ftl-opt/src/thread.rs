//! Jump threading, after FTLC's `ir/jumpthread.cpp`: a way into a block that settles which way leads
//! out of it goes there at once. Each step of an iterator makes an `Option` and tests it right after,
//! so this is what turns those into plain loops.

use crate::cfg::{Graph, last};
use crate::util::{Map, mask};
use ftl_ir::*;

/// Functions of more blocks take too long for what they gain.
const MAX_BLOCKS: usize = 1500;
/// Instructions that may be written twice.
const MAX_COPY: usize = 8;

/// Finds which value stands for one that is now made in several blocks, and joins them with phis
/// where ways meet.
pub struct Join<'a> {
    pub g: &'a Graph,
    pub ty: Ty,
    /// The value at the end of the blocks that make one, and at the start of others.
    pub end: Map<u32, Value>,
    pub start: Map<u32, Value>,
}

impl Join<'_> {
    pub fn at_end(&mut self, f: &mut Function, b: u32) -> Value {
        match self.end.get(&b) {
            Some(&v) => v,
            None => self.at_start(f, b),
        }
    }
    pub fn at_start(&mut self, f: &mut Function, b: u32) -> Value {
        if let Some(&v) = self.start.get(&b) {
            return v;
        }
        let g = self.g;
        if let [p] = *g.preds(b) {
            let v = self.at_end(f, p);
            self.start.insert(b, v);
            return v;
        }
        let v = Value(f.insts.len() as u32);
        f.insts.push(Inst { op: Op::Phi(vec![]), ty: Some(self.ty) });
        f.blocks[b as usize].insert(0, v);
        self.start.insert(b, v);
        let inputs = g.preds(b).iter().map(|&p| (Block(p), self.at_end(f, p))).collect();
        f.insts[v.idx()].op = Op::Phi(inputs);
        v
    }
}

/// A block that was written again for some of the ways into it.
pub struct Copy {
    of: u32,
    pub to: Block,
    values: Map<u32, Value>,
}

/// How many instructions a copy of the block has besides its phis, if it may be copied.
pub fn weight(f: &Function, b: u32) -> Option<usize> {
    let list = &f.blocks[b as usize];
    let mut n = 0;
    for &v in &list[..list.len() - 1] {
        match f.inst(v).op {
            Op::Phi(_) | Op::Const(_) | Op::Undef | Op::SymAddr(_) | Op::NonZero(_) => {}
            Op::Store { .. } | Op::Mark { .. } => n += 1,
            Op::Hi(_) | Op::Alloca { .. } | Op::Param(_) => return None,
            ref op if op.has_effect() => return None,
            _ => n += 1,
        }
    }
    Some(n)
}

/// Writes `b` again for the ways from `from`; `only` is the one block it then leads to, if that is
/// settled. Uses of what `b` makes are wrong until `join`.
pub fn copy(f: &mut Function, b: u32, from: &[u32], only: Option<Block>) -> Copy {
    let list = f.blocks[b as usize].clone();
    let to = f.new_block();
    let mut values: Map<u32, Value> = Map::default();
    for (k, &v) in list.iter().enumerate() {
        let mut i = f.inst(v).clone();
        if let Op::Phi(inputs) = &mut i.op {
            inputs.retain(|x| from.contains(&x.0.0));
            let Op::Phi(rest) = &mut f.insts[v.idx()].op else { unreachable!() };
            rest.retain(|x| !from.contains(&x.0.0));
        } else {
            i.op.for_each_operand_mut(|x| {
                if let Some(&y) = values.get(&x.0) {
                    *x = y
                }
            });
        }
        if k + 1 == list.len() {
            if let Some(t) = only {
                i.op = Op::Br(t);
            }
        } else {
            values.insert(v.0, Value(f.insts.len() as u32));
        }
        f.push(to, i.op, i.ty);
    }
    for &p in from {
        let end = *f.blocks[p as usize].last().unwrap();
        f.insts[end.idx()].op.for_each_successor_mut(|x| {
            if x.0 == b {
                *x = to
            }
        });
    }
    let mut next = vec![];
    last(f, to.0).for_each_successor(|s| {
        if !next.contains(&s) {
            next.push(s)
        }
    });
    for s in next {
        for k in 0..f.blocks[s.idx()].len() {
            let v = f.blocks[s.idx()][k];
            let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { break };
            if let Some(&(_, x)) = inputs.iter().find(|i| i.0.0 == b) {
                inputs.push((to, values.get(&x.0).copied().unwrap_or(x)));
            }
        }
    }
    Copy { of: b, to, values }
}

/// Mends the uses of values that copies made in more than one place.
pub fn join(f: &mut Function, copies: &[Copy]) {
    let g = Graph::new(f);
    let mut of: Map<u32, Vec<usize>> = Map::default();
    copies.iter().enumerate().for_each(|(k, c)| of.entry(c.of).or_default().push(k));
    let mut home = vec![u32::MAX; f.insts.len()];
    for &b in of.keys() {
        for &v in &f.blocks[b as usize] {
            home[v.idx()] = b;
        }
    }
    let mut uses: Vec<(u32, u32, Value)> = vec![];
    for &b in &g.order {
        for &v in &f.blocks[b as usize] {
            let op = &f.inst(v).op;
            let is_phi = matches!(op, Op::Phi(_));
            op.for_each_operand(|x| {
                let h = home[x.idx()];
                if h != u32::MAX && (is_phi || h != b) {
                    uses.push((x.0, b, v));
                }
            });
        }
    }
    uses.sort_unstable();
    uses.dedup();
    for list in uses.chunk_by(|a, b| a.0 == b.0) {
        let v = Value(list[0].0);
        // Those can be made anywhere again.
        let fixed = matches!(f.inst(v).op, Op::Const(_) | Op::Undef | Op::SymAddr(_));
        let h = home[v.idx()];
        let mut j = Join { g: &g, ty: f.ty(v), end: Map::default(), start: Map::default() };
        j.end.insert(h, v);
        for &k in &of[&h] {
            j.end.insert(copies[k].to.0, copies[k].values[&v.0]);
        }
        for &(_, b, u) in list {
            if let Op::Phi(inputs) = &f.inst(u).op {
                let mut inputs = inputs.clone();
                for i in &mut inputs {
                    if i.1 == v && i.0.0 != h {
                        i.1 = j.at_end(f, i.0.0);
                    }
                }
                f.insts[u.idx()].op = Op::Phi(inputs);
                continue;
            }
            let x = if fixed {
                let new = Value(f.insts.len() as u32);
                let i = f.inst(v).clone();
                f.insts.push(i);
                let at = f.blocks[b as usize].iter().take_while(|v| matches!(f.insts[v.idx()].op, Op::Phi(_))).count();
                f.blocks[b as usize].insert(at, new);
                new
            } else {
                j.at_start(f, b)
            };
            f.insts[u.idx()].op.for_each_operand_mut(|y| {
                if *y == v {
                    *y = x
                }
            });
        }
    }
}

/// What `v`, made in block `b`, is when coming from `p`.
fn settled(f: &Function, b: u32, p: u32, v: Value, depth: u32) -> Option<u64> {
    let ty = f.inst(v).ty?;
    let k = match f.inst(v).op {
        Op::Const(k) => k,
        Op::Phi(ref inputs) if depth < 4 && f.blocks[b as usize].contains(&v) => {
            let x = inputs.iter().find(|i| i.0.0 == p)?.1;
            if let Op::Const(k) = f.inst(x).op { k } else { return None }
        }
        Op::Cmp(op, x, y) if depth < 4 && !op.is_float() => {
            let t = f.ty(x);
            if t.is_wide() {
                return None;
            }
            let (x, y) = (settled(f, b, p, x, depth + 1)?, settled(f, b, p, y, depth + 1)?);
            crate::simplify::cmp_eval(op, t, x, y) as u64
        }
        Op::Bin(op @ (Bin::And | Bin::Or | Bin::Xor | Bin::Add | Bin::Sub), x, y) if depth < 4 && !ty.is_wide() => {
            let (x, y) = (settled(f, b, p, x, depth + 1), settled(f, b, p, y, depth + 1));
            match (op, x, y) {
                (Bin::And, Some(0), _) | (Bin::And, _, Some(0)) => 0,
                (Bin::And, Some(x), Some(y)) => x & y,
                (Bin::Or, Some(x), Some(y)) => x | y,
                (Bin::Xor, Some(x), Some(y)) => x ^ y,
                (Bin::Add, Some(x), Some(y)) => x.wrapping_add(y),
                (Bin::Sub, Some(x), Some(y)) => x.wrapping_sub(y),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(k & mask(ty))
}

/// Tells whether anything changed.
pub fn thread(f: &mut Function) -> bool {
    if f.blocks.len() < 3 || f.blocks.len() > MAX_BLOCKS {
        return false;
    }
    let mut any = false;
    for _ in 0..4 {
        // Only a block that starts with a phi and ends with a choice is of interest.
        let may = |b: &Vec<Value>| matches!(f.inst(b[0]).op, Op::Phi(_)) && matches!(f.inst(*b.last().unwrap()).op, Op::CondBr { .. } | Op::Switch { .. });
        if !f.blocks.iter().any(may) {
            break;
        }
        let g = Graph::new(f);
        let mut copies: Vec<Copy> = vec![];
        let mut touched = vec![false; f.blocks.len()];
        for (at, &b) in g.order.iter().enumerate().skip(1) {
            let preds = g.preds(b);
            let on = match *last(f, b) {
                Op::CondBr { cond, .. } => cond,
                Op::Switch { on, .. } => on,
                _ => continue,
            };
            // A loop keeps its one entry.
            if preds.len() < 2 || touched[b as usize] || preds.iter().any(|&p| g.rpo[p as usize] >= at as u32 || touched[p as usize]) {
                continue;
            }
            if !matches!(f.inst(f.blocks[b as usize][0]).op, Op::Phi(_)) || weight(f, b).is_none_or(|n| n > MAX_COPY) {
                continue;
            }
            let mut ways: Vec<(Block, Vec<u32>)> = vec![];
            for &p in preds {
                if !matches!(last(f, p), Op::Br(_) | Op::CondBr { .. } | Op::Switch { .. }) {
                    continue;
                }
                let Some(k) = settled(f, b, p, on, 0) else { continue };
                let to = match last(f, b) {
                    Op::CondBr { t, f: e, .. } => {
                        if k as u8 != 0 {
                            *t
                        } else {
                            *e
                        }
                    }
                    Op::Switch { on, cases, default } => {
                        let m = mask(f.ty(*on));
                        cases.iter().find(|c| (c.0 ^ k) & m == 0).map_or(*default, |c| c.1)
                    }
                    _ => unreachable!(),
                };
                match ways.iter_mut().find(|w| w.0 == to) {
                    Some(w) => w.1.push(p),
                    None => ways.push((to, vec![p])),
                }
            }
            for (to, from) in ways {
                copies.push(copy(f, b, &from, Some(to)));
                from.iter().for_each(|&p| touched[p as usize] = true);
                touched[b as usize] = true;
            }
        }
        if copies.is_empty() {
            break;
        }
        join(f, &copies);
        any = true;
        crate::cfg::clean(f);
    }
    any
}
