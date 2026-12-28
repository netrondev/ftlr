//! Turns the body of a future, which waits in the middle, into a function that returns there and
//! goes on in a later call.
//!
//! What is still needed after waiting moves from the stack and from registers to the frame, which
//! is the future itself. The frame begins with what the future captured and a number: 0 before the
//! start, 1 at the end, 2 while it runs and after a panic, and from 3 on the place where it waits.

use crate::cfg::{Graph, last};
use crate::share::{Flag, Shared, known_flags};
use crate::util::Map;
use ftl_ir::*;

pub const RUNS: u64 = 2;
const FIRST: u64 = 3;

struct Split<'a> {
    f: &'a mut Function,
    /// The parameter that points to the frame.
    me: Value,
    /// Where the code for panics finds that.
    held: Option<Value>,
    size: u64,
    /// Bytes before `size` that nothing uses.
    gaps: Vec<(u64, u64)>,
    align: u32,
    def: Vec<u32>,
    /// Place in the frame.
    slot: Map<Value, u64>,
    /// What was there before `rewrite`, of values that `get` may work out again.
    first: Map<Value, Op>,
    crosses: Vec<bool>,
    /// The blocks that run after a panic.
    landed: Vec<bool>,
    /// What the current block has already.
    here: Map<Value, Value>,
    out: Vec<Value>,
}

/// `me` and `cx` are the numbers of the parameters for the frame and for the context, which is 0
/// if the future is destroyed; `state` is where the frame has the number and of which type it is,
/// and the first bytes, up to the end of it, are taken. Gives the size and alignment of the whole frame.
pub fn split(f: &mut Function, me: u32, cx: u32, state: (u64, Ty)) -> (u64, u32) {
    let size = state.0 + state.1.size() as u64;
    let mut there = vec![false; f.insts.len()];
    f.blocks[0].iter().for_each(|v| there[v.idx()] = true);
    // Those are no reason to keep a pointer while waiting.
    for b in &mut f.blocks {
        b.retain(|v| !matches!(f.insts[v.idx()].op, Op::NonZero(_)));
    }
    for i in &mut f.insts {
        if let Op::Suspend { live, .. } = &mut i.op {
            *live = std::mem::take(live).into_iter().filter(|v| there[v.idx()]).collect();
        }
    }
    crate::share::settle(f);
    crate::quick(f, true);
    pads_apart(f);
    let waits: Vec<Block> =
        (0..f.blocks.len()).filter(|&b| f.blocks[b].last().is_some_and(|&v| matches!(f.inst(v).op, Op::Suspend { .. }))).map(|b| Block(b as u32)).collect();

    let mut used: Map<Value, ()> = Map::default();
    let mut frame: Vec<Value> = vec![];
    for &b in &waits {
        if let Op::Suspend { live, .. } = last(f, b.0) {
            frame.extend(live.iter());
        }
    }
    frame.sort_unstable();
    frame.dedup();
    for i in f.blocks.iter().flatten().map(|&v| f.inst(v)) {
        if !matches!(i.op, Op::Suspend { .. } | Op::Gone(_)) {
            i.op.for_each_operand(|x| _ = used.insert(x, ()));
        }
    }
    frame.retain(|v| used.contains_key(v));
    let shared = Shared::new(f, &frame);
    shared.needless().for_each(|v| frame.retain(|x| *x != v));
    let flags = known_flags(f, &mut frame, &waits);

    // The entry keeps what every call needs; the rest of it runs once.
    let start = f.new_block();
    let old = std::mem::take(&mut f.blocks[0]);
    let mut params = [None; 2];
    let mut rest = vec![];
    for v in old {
        match f.inst(v).op {
            Op::Param(k) if k == me => params[0] = Some(v),
            Op::Param(k) if k == cx => params[1] = Some(v),
            Op::Param(_) => {}
            Op::Alloca { .. } if frame.contains(&v) => continue,
            Op::Alloca { .. } => {}
            Op::Mark { ptr, .. } if !frame.contains(&ptr) => {}
            _ => {
                rest.push(v);
                continue;
            }
        }
        f.blocks[0].push(v);
    }
    let [me, cx] = [(params[0], me), (params[1], cx)].map(|(v, k)| v.unwrap_or_else(|| f.push(Block(0), Op::Param(k), Some(Ty::I64))));
    let end = rest.pop().unwrap();
    f.blocks[start.idx()] = rest;
    let dispatch = f.new_block();
    let (body, pads) = match &f.inst(end).op {
        Op::Pads { body, pads } => (*body, Some(pads.clone())),
        Op::Br(b) => (*b, None),
        // It never waits, and it is only one block.
        op => {
            let op = op.clone();
            let only = f.new_block();
            f.push(only, op, None);
            (only, None)
        }
    };
    f.push(start, Op::Br(body), None);
    let rename = |f: &mut Function, to: Block, old: Block, new: Block| {
        for k in 0..f.blocks[to.idx()].len() {
            let v = f.blocks[to.idx()][k];
            let Op::Phi(inputs) = &mut f.insts[v.idx()].op else {
                break;
            };
            inputs.iter_mut().filter(|i| i.0 == old).for_each(|i| i.0 = new);
        }
    };
    rename(f, body, Block(0), start);

    assert!(state.1.size() > 1 || waits.len() < 250, "the state of a future has too few bits");
    // One block after each place to wait, where it goes on.
    let mut again = vec![];
    for (&b, flags) in waits.iter().zip(flags) {
        let r = f.new_block();
        let v = *f.blocks[b.idx()].last().unwrap();
        let Op::Suspend { resume, drop, .. } = &mut f.insts[v.idx()].op else { unreachable!() };
        let (go, gone) = (*resume, *drop);
        (*resume, *drop) = (r, r);
        rename(f, go, b, r);
        rename(f, gone, b, r);
        for Flag { at: ptr, on, mark } in flags {
            let op = if mark {
                Op::Mark { ptr, on }
            } else {
                let val = f.push(r, Op::Const(on as u64), Some(Ty::I8));
                Op::Store { ptr, val }
            };
            f.push(r, op, None);
        }
        let zero = f.push(r, Op::Const(0), Some(Ty::I64));
        let c = f.push(r, Op::Cmp(Cmp::Eq, cx, zero), Some(Ty::I8));
        f.push(r, Op::CondBr { cond: c, t: gone, f: go }, None);
        again.push(r);
    }
    let mut held = None;
    let mut landed = vec![false; f.blocks.len()];
    let go = match pads {
        Some(pads) => {
            let slot = f.push(Block(0), Op::Alloca { size: 8, align: 8 }, Some(Ty::I64));
            f.push(Block(0), Op::AtomicStore { ptr: slot, val: me, fence: false }, None);
            held = Some(slot);
            let mut work: Vec<Block> = pads.iter().map(|p| p.0).collect();
            while let Some(b) = work.pop() {
                if !std::mem::replace(&mut landed[b.idx()], true) {
                    last(f, b.0).for_each_successor(|s| work.push(s));
                }
            }
            Op::Pads { body: dispatch, pads }
        }
        None => Op::Br(dispatch),
    };
    f.push(Block(0), go, None);
    let k = f.push(dispatch, Op::Const(state.0), Some(Ty::I64));
    let at = f.push(dispatch, Op::Bin(Bin::Add, me, k), Some(Ty::I64));
    let on = f.push(dispatch, Op::Load(at), Some(state.1));
    let cases = again.iter().enumerate().map(|(k, &b)| (k as u64 + FIRST, b)).collect();
    f.push(dispatch, Op::Switch { on, cases, default: start }, None);

    let mut def = vec![u32::MAX; f.insts.len()];
    for (b, list) in f.blocks.iter().enumerate() {
        list.iter().for_each(|v| def[v.idx()] = b as u32);
    }
    let crosses = vec![false; f.insts.len()];
    let mut s = Split {
        f,
        me,
        held,
        size,
        gaps: vec![],
        align: state.1.size(),
        def,
        slot: Map::default(),
        first: Map::default(),
        crosses,
        landed,
        here: Map::default(),
        out: vec![],
    };
    frame.sort_by_key(|v| if let Op::Alloca { align, .. } = s.f.inst(*v).op { std::cmp::Reverse(align) } else { std::cmp::Reverse(0) });
    for v in frame {
        let Op::Alloca { size, align } = s.f.inst(v).op else { unreachable!() };
        if shared.which.contains(&v) {
            s.align = s.align.max(align);
        } else {
            s.take(v, size, align);
        }
    }
    let (places, end) = shared.places(s.f, s.size);
    s.slot.extend(shared.which.iter().zip(places).filter_map(|(v, p)| Some((*v, p?))));
    s.size = end;
    s.find();
    s.rewrite();
    for (k, &b) in waits.iter().enumerate() {
        let v = s.f.blocks[b.idx()].pop().unwrap();
        let Op::Suspend { vals, .. } = std::mem::replace(&mut s.f.insts[v.idx()].op, Op::Undef) else { unreachable!() };
        s.set_state(b, state, k as u64 + FIRST);
        s.f.push(b, Op::Ret(vals), None);
        let r = again[k];
        let end = s.f.blocks[r.idx()].pop().unwrap();
        s.set_state(r, state, RUNS);
        s.f.blocks[r.idx()].push(end);
    }
    let (size, align) = (s.size, s.align);
    f.prune();
    crate::check(f, "split");
    (size, align)
}

/// Makes each block for panics begin again with nothing but a note of the panic, for the inliner.
fn pads_apart(f: &mut Function) {
    let Op::Pads { pads, .. } = last(f, 0) else {
        return;
    };
    for (b, _) in pads.clone() {
        let caught = f.blocks[b.idx()][0];
        let rest = f.new_block();
        let list = f.blocks[b.idx()].split_off(1);
        f.insts.push(Inst { op: Op::Alloca { size: 8, align: 8 }, ty: Some(Ty::I64) });
        let slot = Value(f.insts.len() as u32 - 1);
        f.blocks[0].insert(0, slot);
        let x = f.push(rest, Op::Load(slot), Some(Ty::I64));
        for i in &mut f.insts {
            i.op.for_each_operand_mut(|v| {
                if *v == caught {
                    *v = x
                }
            });
        }
        for i in &mut f.insts {
            if let Op::Phi(inputs) = &mut i.op {
                inputs.iter_mut().filter(|i| i.0 == b).for_each(|i| i.0 = rest);
            }
        }
        f.blocks[rest.idx()].extend(list);
        f.push(b, Op::Store { ptr: slot, val: caught }, None);
        f.push(b, Op::Br(rest), None);
    }
}

impl Split<'_> {
    fn take(&mut self, v: Value, size: u64, align: u32) {
        let up = |x: u64| x.next_multiple_of(align as u64);
        let at = match self.gaps.iter().position(|g| up(g.0) + size <= g.1) {
            Some(k) => {
                let (from, to) = self.gaps.swap_remove(k);
                let at = up(from);
                self.gaps.extend([(from, at), (at + size, to)].into_iter().filter(|g| g.0 < g.1));
                at
            }
            None => {
                let (from, at) = (self.size, up(self.size));
                if from < at {
                    self.gaps.push((from, at));
                }
                self.size = at + size;
                at
            }
        };
        self.slot.insert(v, at);
        self.align = self.align.max(align);
    }
    fn set_state(&mut self, b: Block, (at, ty): (u64, Ty), to: u64) {
        let k = self.f.push(b, Op::Const(at), Some(Ty::I64));
        let ptr = self.f.push(b, Op::Bin(Bin::Add, self.me, k), Some(Ty::I64));
        let val = self.f.push(b, Op::Const(to), Some(ty));
        self.f.push(b, Op::Store { ptr, val }, None);
    }
    /// Whether it is as good to work the value out again as to keep it.
    fn is_cheap(&self, v: Value) -> bool {
        match self.f.inst(v).op {
            Op::Const(_) | Op::Undef | Op::Param(_) | Op::SymAddr(_) | Op::TlsAddr(_) | Op::Alloca { .. } => true,
            Op::Bin(Bin::Add, a, b) => self.is_cheap(a) && self.is_cheap(b),
            _ => false,
        }
    }
    /// Finds the values that are used after waiting.
    fn find(&mut self) {
        let g = Graph::new(self.f);
        let mut uses: Vec<(Value, u32)> = vec![];
        for &b in &g.order {
            for &v in &self.f.blocks[b as usize] {
                match &self.f.inst(v).op {
                    Op::Phi(inputs) => uses.extend(inputs.iter().filter(|i| self.def[i.1.idx()] != i.0.0).map(|i| (i.1, i.0.0))),
                    op => op.for_each_operand(|x| {
                        if self.def[x.idx()] != b {
                            uses.push((x, b));
                        }
                    }),
                }
            }
        }
        uses.sort_unstable();
        uses.dedup();
        let mut seen = vec![Value(u32::MAX); self.f.blocks.len()];
        let mut work = vec![];
        let mut found = vec![];
        for (v, b) in uses {
            if self.crosses[v.idx()] || self.slot.contains_key(&v) {
                continue;
            }
            if std::mem::replace(&mut seen[b as usize], v) != v {
                work.push(b);
            }
            while let Some(b) = work.pop() {
                for &p in g.preds(b) {
                    if matches!(last(self.f, p), Op::Suspend { .. }) {
                        self.crosses[v.idx()] = true;
                    }
                    if p != self.def[v.idx()] && std::mem::replace(&mut seen[p as usize], v) != v {
                        work.push(p);
                    }
                }
            }
            if self.crosses[v.idx()] && !self.is_cheap(v) {
                found.push(v);
            }
        }
        found.sort_by_key(|&v| std::cmp::Reverse(self.f.ty(v).size()));
        for v in found {
            let size = self.f.ty(v).size();
            self.take(v, size as u64, size);
        }
    }
    fn emit(&mut self, op: Op, ty: Option<Ty>) -> Value {
        self.f.insts.push(Inst { op, ty });
        let v = Value(self.f.insts.len() as u32 - 1);
        self.out.push(v);
        v
    }
    fn frame(&mut self, b: u32, at: u64) -> Value {
        let mut base = self.me;
        if self.landed[b as usize] {
            base = match self.here.get(&self.me) {
                Some(&v) => v,
                None => {
                    let v = self.emit(Op::AtomicLoad(self.held.unwrap()), Some(Ty::I64));
                    self.here.insert(self.me, v);
                    v
                }
            };
        }
        let k = self.emit(Op::Const(at), Some(Ty::I64));
        self.emit(Op::Bin(Bin::Add, base, k), Some(Ty::I64))
    }
    /// The value for a use in block `b`; what it needs goes to `out`.
    fn get(&mut self, b: u32, v: Value, all: bool) -> Value {
        let is_memory = matches!(self.f.inst(v).op, Op::Alloca { .. });
        if let Some(&at) = self.slot.get(&v)
            && (is_memory || self.def[v.idx()] != b)
        {
            if let Some(&x) = self.here.get(&v) {
                return x;
            }
            let mut x = self.frame(b, at);
            if !is_memory {
                x = self.emit(Op::Load(x), Some(self.f.ty(v)));
            }
            self.here.insert(v, x);
            return x;
        }
        // The entry comes before everything.
        if matches!(self.def.get(v.idx()), Some(0) | None | Some(&u32::MAX)) || self.def[v.idx()] == b || !(all || self.crosses[v.idx()]) {
            return v;
        }
        if let Some(&x) = self.here.get(&v) {
            return x;
        }
        let mut op = self.first.get(&v).unwrap_or(&self.f.inst(v).op).clone();
        let ty = self.f.inst(v).ty;
        op.for_each_operand_mut(|x| *x = self.get(b, *x, true));
        let x = self.emit(op, ty);
        self.here.insert(v, x);
        x
    }
    fn rewrite(&mut self) {
        let mut inputs = vec![];
        for b in 0..self.f.blocks.len() as u32 {
            let list = std::mem::take(&mut self.f.blocks[b as usize]);
            self.here.clear();
            self.out = Vec::with_capacity(list.len());
            // Values to keep, once nothing stands in between any more.
            let mut late: Vec<Value> = vec![];
            for v in list {
                let op = &self.f.inst(v).op;
                if let Op::Phi(list) = op {
                    inputs.extend((0..list.len()).map(|k| (v, k)));
                    late.extend(self.slot.contains_key(&v).then_some(v));
                    self.out.push(v);
                    continue;
                }
                if !matches!(op, Op::Hi(_)) {
                    self.keep(b, &mut late);
                }
                let mut op = std::mem::replace(&mut self.f.insts[v.idx()].op, Op::Undef);
                if matches!(op, Op::Bin(Bin::Add, ..)) {
                    self.first.insert(v, op.clone());
                }
                if let Op::Suspend { live, .. } = &mut op {
                    *live = [].into();
                }
                op.for_each_operand_mut(|x| *x = self.get(b, *x, false));
                self.f.insts[v.idx()].op = op;
                self.out.push(v);
                late.extend((self.slot.contains_key(&v) && b != 0).then_some(v));
            }
            self.f.blocks[b as usize] = std::mem::take(&mut self.out);
        }
        // What comes into a block from others is made at their ends.
        inputs.sort_by_key(|&(v, k)| if let Op::Phi(list) = &self.f.inst(v).op { list[k].0 } else { Block(0) });
        let mut at = u32::MAX;
        for (v, k) in inputs {
            let Op::Phi(list) = &self.f.inst(v).op else { unreachable!() };
            let (from, x) = list[k];
            if from.0 != at {
                self.here.clear();
                at = from.0;
            }
            let x = self.get(from.0, x, false);
            let Op::Phi(list) = &mut self.f.insts[v.idx()].op else { unreachable!() };
            list[k].1 = x;
            let block = &mut self.f.blocks[from.idx()];
            let n = block.len() - 1;
            block.splice(n..n, self.out.drain(..));
        }
    }
    fn keep(&mut self, b: u32, late: &mut Vec<Value>) {
        for v in late.drain(..) {
            let ptr = self.frame(b, self.slot[&v]);
            self.emit(Op::Store { ptr, val: v }, None);
        }
    }
}
