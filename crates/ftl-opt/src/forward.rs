//! Memory over blocks: loads whose value is known on every way to them (FTLC's
//! `forward_stores_through_joins`), and stores that nothing reads.
//!
//! `simplify` knows what was stored in the blocks that a block must come through. Where ways meet,
//! and at the start of loops, it has to forget; here the value becomes a phi. The length of a
//! `Vec` that a loop fills is the usual case: `push` stores it each round and loads it in the next.
//! Where a way into a loop does not know the value, such as after the call that makes the `Vec`
//! larger, it is loaded on that way, and not in each round.

use crate::cfg::{Graph, NONE, last};
use crate::loops::{Part, Shape, in_local, meets, place};
use crate::simplify::{Locals, PANICS, escapes, sees};
use crate::thread::Join;
use crate::util::{Map, Subst};
use ftl_ir::*;

/// Longer functions, ways and lists of stores take too long for what they gain.
const MAX_BLOCKS: usize = 1500;
const MAX_WAY: usize = 60;
const MAX_STEPS: usize = 60_000;
/// The loads put on ways into one loop.
const MAX_LOADS: u8 = 8;

enum Effect {
    Load(Part),
    Store(Part, Value),
    /// Writes there something that is not known.
    Write(Part),
    /// May write to everything that others may see, and to the locals it gets.
    All,
}

enum Found {
    Is(Value),
    /// Something that is not known, or not as this type.
    Lost,
    Nothing,
}

/// The value that each of some blocks leaves, and the blocks that leave one that is not known.
type Ways = (Vec<(u32, Value)>, Vec<u32>);

struct Memory {
    g: Graph,
    locals: Locals,
    /// What each block does, in order.
    of: Vec<Vec<(Value, Effect)>>,
    steps: usize,
}

fn describe(f: &Function, v: Value) -> Option<Effect> {
    let size = |n: Value| if let Op::Const(n) = f.inst(n).op { Some(n) } else { None };
    Some(match f.inst(v).op {
        Op::Load(p) => Effect::Load((place(f, p), Some(f.ty(v).size() as u64))),
        Op::Store { ptr, val } => Effect::Store((place(f, ptr), Some(f.ty(val).size() as u64)), val),
        Op::MemCopy { dst, len, .. } | Op::MemMove { dst, len, .. } | Op::MemSet { dst, len, .. } => Effect::Write((place(f, dst), size(len))),
        // A flag for panics; in a future it may be read by its drop glue, which may be inlined here.
        Op::Mark { ptr, .. } => Effect::Write((place(f, ptr), Some(1))),
        Op::NonZero(_) | Op::Caught => return None,
        ref op if op.has_effect() && !op.is_terminator() => Effect::All,
        _ => return None,
    })
}

fn args_of(f: &Function, v: Value) -> &[Value] {
    if let Op::Call { args, .. } = &f.inst(v).op { args } else { &[] }
}

impl Memory {
    /// What the last of these leaves in a place.
    fn after(&mut self, f: &Function, b: u32, upto: usize, part: Part, ty: Ty) -> Found {
        for (v, e) in self.of[b as usize][..upto].iter().rev() {
            self.steps += 1;
            match e {
                Effect::Load(p) if p.0 == part.0 && f.ty(*v) == ty => return Found::Is(*v),
                Effect::Load(_) => {}
                Effect::Store(p, val) if p.0 == part.0 && f.ty(*val) == ty => return Found::Is(*val),
                Effect::Store(p, _) | Effect::Write(p) if meets(f, &self.locals, *p, part) => return Found::Lost,
                Effect::Store(..) | Effect::Write(_) => {}
                Effect::All if sees(f, &self.locals.kinds, &self.locals.root, args_of(f, *v), part.0.0) => return Found::Lost,
                Effect::All => {}
            }
        }
        Found::Nothing
    }

    /// The blocks that leave a value in this place on the ways to the start of `b`, and those that
    /// leave one that is not known, if this ends at such blocks on all ways.
    fn ways(&mut self, f: &Function, b: u32, part: Part, ty: Ty, home: u32) -> Option<Ways> {
        let mut ends = vec![];
        let mut lost = vec![];
        let mut seen: Vec<u32> = vec![];
        let mut work = vec![b];
        while let Some(b) = work.pop() {
            // Of the start of the function nothing is known, nor of memory from before the address.
            if self.g.preds(b).is_empty() || home == b {
                return None;
            }
            for k in 0..self.g.preds(b).len() {
                let p = self.g.preds(b)[k];
                match last(f, p) {
                    // A panic comes from the middle of some block.
                    Op::Pads { body, .. } if body.0 != b => return None,
                    Op::Suspend { .. } => return None,
                    _ => {}
                }
                if seen.contains(&p) {
                    continue;
                }
                seen.push(p);
                if seen.len() > MAX_WAY {
                    return None;
                }
                match self.after(f, p, self.of[p as usize].len(), part, ty) {
                    Found::Is(v) => ends.push((p, v)),
                    Found::Lost => lost.push(p),
                    // A local has no value yet where the function starts.
                    Found::Nothing if p == 0 && home == 0 => lost.push(p),
                    Found::Nothing => work.push(p),
                }
            }
        }
        (!ends.is_empty() && lost.len() <= 3).then_some((ends, lost))
    }
}

/// Whether it is worth to load on the ways into a loop what each round loads.
struct WaysIn {
    s: Shape,
    /// The innermost loop of each block, and the loads for each loop so far.
    of: Vec<u32>,
    loads: Vec<u8>,
}

impl WaysIn {
    fn new(f: &Function) -> WaysIn {
        let s = Shape::new(f);
        let mut of = vec![NONE; f.blocks.len()];
        for (k, l) in s.loops.iter().enumerate().rev() {
            l.blocks.iter().for_each(|&b| of[b as usize] = k as u32);
        }
        WaysIn { of, loads: vec![0; s.loops.len()], s }
    }
    /// A load at the end of each of `from` instead of the one in `b`.
    fn pays(&mut self, b: u32, from: &[u32]) -> bool {
        let Some(l) = self.s.loops.get(self.of[b as usize] as usize) else { return false };
        // It runs in each round, and none of the others is in a loop of its own.
        let good = l.latches.iter().all(|&x| self.s.holds(b, x))
            && from.iter().all(|&p| self.s.loops.get(self.of[p as usize] as usize).is_none_or(|l| l.blocks.contains(&b)));
        let n = &mut self.loads[self.of[b as usize] as usize];
        if !good || *n == MAX_LOADS {
            return false;
        }
        *n += 1;
        true
    }
}

/// Tells whether anything changed.
pub fn forward(f: &mut Function, module: &Module) -> bool {
    if f.blocks.len() < 2 || f.blocks.len() > MAX_BLOCKS {
        return false;
    }
    let g = Graph::new(f);
    let mut of: Vec<Vec<(Value, Effect)>> = f.blocks.iter().map(|_| vec![]).collect();
    let mut home = vec![NONE; f.insts.len()];
    let (mut loads, mut stores, mut copied) = (false, false, false);
    for &b in &g.order {
        for &v in &f.blocks[b as usize] {
            home[v.idx()] = b;
            if let Some(e) = describe(f, v) {
                loads |= b != 0 && matches!(e, Effect::Load(_));
                stores |= matches!(e, Effect::Store(..));
                copied |= matches!(f.inst(v).op, Op::MemCopy { .. });
                of[b as usize].push((v, e));
            }
        }
    }
    if !loads && !stores && !copied {
        return false;
    }
    let locals = escapes(f, &g, module);
    let mut m = Memory { g, locals, of, steps: 0 };
    let mut subst = Subst::new(f.insts.len());
    let mut any = false;
    // The values at the ends and starts of blocks, for each place and type.
    type Values = (Map<u32, Value>, Map<u32, Value>);
    let mut known: Map<(Value, i64, Ty), Values> = Map::default();
    let mut unknown: Map<(Value, i64, Ty, u32), ()> = Map::default();
    let mut ways_in: Option<WaysIn> = None;
    let order = std::mem::take(&mut m.g.order);
    for &b in order.iter().skip(1) {
        for k in 0..m.of[b as usize].len() {
            let (v, Effect::Load(part)) = m.of[b as usize][k] else { continue };
            let ty = f.ty(v);
            let (base, at) = part.0;
            if m.steps > MAX_STEPS || home[base.idx()] == b || unknown.contains_key(&(base, at, ty, b)) {
                continue;
            }
            match m.after(f, b, k, part, ty) {
                Found::Is(x) => {
                    subst.set(v, x);
                    any = true;
                    continue;
                }
                Found::Lost => continue,
                Found::Nothing => {}
            }
            let (ends, starts) = known.entry((base, at, ty)).or_default();
            if !starts.contains_key(&b) {
                let found = m.ways(f, b, part, ty, home[base.idx()]).filter(|(_, lost)| {
                    lost.is_empty() || in_local(f, part.0, ty.size() as u64) && ways_in.get_or_insert_with(|| WaysIn::new(f)).pays(b, lost)
                });
                let Some((found, lost)) = found else {
                    unknown.insert((base, at, ty, b), ());
                    continue;
                };
                ends.extend(found);
                for p in lost {
                    let mut list = vec![];
                    let mut make = |op: Op, ty: Ty| {
                        f.insts.push(Inst { op, ty: Some(ty) });
                        list.push(Value(f.insts.len() as u32 - 1));
                        list[list.len() - 1]
                    };
                    let mut ptr = base;
                    if at != 0 {
                        let k = make(Op::Const(at as u64), Ty::I64);
                        ptr = make(Op::Bin(Bin::Add, base, k), Ty::I64);
                    }
                    let x = make(Op::Load(ptr), ty);
                    let to = &mut f.blocks[p as usize];
                    let end = to.len() - 1;
                    to.splice(end..end, list);
                    m.of[p as usize].push((x, Effect::Load(part)));
                    ends.insert(p, x);
                }
            }
            let mut j = Join { g: &m.g, ty, end: std::mem::take(ends), start: std::mem::take(starts) };
            let x = j.at_start(f, b);
            (*ends, *starts) = (j.end, j.start);
            if x != v {
                subst.set(v, x);
                any = true;
            }
        }
    }
    m.g.order = order;
    if any {
        for i in &mut f.insts {
            i.op.for_each_operand_mut(|x| *x = subst.find(*x));
        }
    }
    any |= copied && copies(f, &m, module);
    any | drop_stores(f, &m)
}

/// A copy from what is a copy itself reads the first one, and so do loads. Rust moves values, so
/// that a large one often goes through several places, most of which nothing reads after this.
fn copies(f: &mut Function, m: &Memory, module: &Module) -> bool {
    struct Copied {
        to: Part,
        from: Part,
        /// Nothing can write to where it comes from.
        fixed: bool,
    }
    let mut edits: Vec<(u32, Value, (Value, i64))> = vec![];
    for (b, list) in m.of.iter().enumerate() {
        let mut now: Vec<Copied> = vec![];
        for (v, e) in list {
            let mut copy = None;
            let read = match f.inst(*v).op {
                Op::MemCopy { dst, src, len } if let Op::Const(n @ 1..) = f.inst(len).op => {
                    copy = Some((place(f, dst), n));
                    Some((place(f, src), n))
                }
                Op::Load(p) => Some((place(f, p), f.ty(*v).size() as u64)),
                _ => None,
            };
            let mut from = read;
            if let Some(((base, at), n)) = read
                && let Some(c) = now.iter().rev().find(|c| c.to.0.0 == base && c.to.0.1 <= at && at + n as i64 <= c.to.0.1 + c.to.1.unwrap() as i64)
            {
                let first = (c.from.0.0, c.from.0.1 + at - c.to.0.1);
                // What is written is no constant.
                if c.fixed || copy.is_none_or(|(to, n)| !meets(f, &m.locals, (first, Some(n)), (to, Some(n)))) {
                    edits.push((b as u32, *v, first));
                    from = Some((first, n));
                }
            }
            match e {
                Effect::Load(_) => {}
                Effect::Store(p, _) | Effect::Write(p) => now.retain(|c| !meets(f, &m.locals, *p, c.to) && (c.fixed || !meets(f, &m.locals, *p, c.from))),
                Effect::All => {
                    let sees = |base: Value| sees(f, &m.locals.kinds, &m.locals.root, args_of(f, *v), base);
                    now.retain(|c| !sees(c.to.0.0) && (c.fixed || !sees(c.from.0.0)));
                }
            }
            if let (Some((to, n)), Some((from, _))) = (copy, from) {
                let (to, from) = ((to, Some(n)), (from, Some(n)));
                let fixed = matches!(f.inst(from.0.0).op, Op::SymAddr(s) if matches!(&module.syms[module.real(s).idx()].def, Def::Data(d) if !d.writable));
                if fixed || !meets(f, &m.locals, to, from) {
                    if now.len() == 8 {
                        now.remove(0);
                    }
                    now.push(Copied { to, from, fixed });
                }
            }
        }
    }
    for &(b, v, (base, at)) in &edits {
        let mut ptr = base;
        if at != 0 {
            let k = f.insts.len() as u32;
            f.insts.push(Inst { op: Op::Const(at as u64), ty: Some(Ty::I64) });
            f.insts.push(Inst { op: Op::Bin(Bin::Add, base, Value(k)), ty: Some(Ty::I64) });
            ptr = Value(k + 1);
            let list = &mut f.blocks[b as usize];
            let here = list.iter().position(|&x| x == v).unwrap();
            list.splice(here..here, [Value(k), ptr]);
        }
        match &mut f.insts[v.idx()].op {
            Op::MemCopy { src, .. } => *src = ptr,
            Op::Load(p) => *p = ptr,
            _ => unreachable!(),
        }
    }
    !edits.is_empty()
}

/// Drops stores to parts of locals that nothing reads.
fn drop_stores(f: &mut Function, m: &Memory) -> bool {
    let local = |base: Value| m.locals.root.get(base.idx()).copied().filter(|&r| r < NONE - 1 && m.locals.kinds[r as usize] >= PANICS);
    let mut reads: Map<u32, Vec<Part>> = Map::default();
    let size = |n: Value| if let Op::Const(n) = f.inst(n).op { Some(n) } else { None };
    for &v in f.blocks.iter().flatten() {
        let (p, n) = match f.inst(v).op {
            Op::Load(p) => (p, Some(f.ty(v).size() as u64)),
            Op::MemCopy { src, len, .. } | Op::MemMove { src, len, .. } => (src, size(len)),
            Op::Suspend { .. } => return false,
            _ => continue,
        };
        let at = place(f, p);
        match m.locals.root.get(at.0.idx()) {
            // It may be in any of them.
            Some(&r) if r == NONE - 1 => return false,
            Some(&r) if r != NONE => reads.entry(r).or_default().push((at, n)),
            Some(_) => {}
            None => return false,
        }
    }
    let mut dead = vec![];
    for list in &m.of {
        for (v, e) in list {
            let part = match e {
                Effect::Store(part, _) => part,
                Effect::Write(part) if matches!(f.inst(*v).op, Op::MemCopy { .. } | Op::MemSet { .. }) => part,
                _ => continue,
            };
            // An address that a phi gives is not `local`, so its stores stay.
            if let Some(r) = local(part.0.0)
                && reads.get(&r).is_none_or(|list| list.len() < 200 && !list.iter().any(|&p| p.0.0 != part.0.0 || meets(f, &m.locals, p, *part)))
            {
                dead.push(*v);
            }
        }
    }
    dead.sort_unstable();
    if !dead.is_empty() {
        f.blocks.iter_mut().for_each(|b| b.retain(|v| dead.binary_search(v).is_err()));
    }
    !dead.is_empty()
}
