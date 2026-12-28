//! What code generation decides before registers are assigned: which instructions are needed,
//! which are folded into their user, and the live interval of every value. Ported from FTLC's
//! `backend/funcalloc.h`.

use crate::flow::{Flow, LiveOut, successors};
use crate::regalloc::{Intervals, Mask};
use ftl_ir::*;

const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Base {
    Val(Value),
    /// The memory of an alloca.
    Frame(Value),
}

/// `base + (index << scale) + disp`
#[derive(Clone, Copy, Debug)]
pub struct Addr {
    pub base: Base,
    pub index: Option<(Value, u8)>,
    pub disp: i32,
}

pub struct Plan<'a> {
    pub f: &'a Function,
    pub flow: Flow,
    uses: Vec<u32>,
    /// How many of these are addresses of loads and stores in the same block.
    near: Vec<u32>,
    block_of: Vec<u32>,
    /// How many instructions that may write to memory come before it.
    time: Vec<u32>,
    /// For a two-result instruction, the `Hi` that stands for all its `Hi`s.
    hi: Vec<u32>,
    pub needed: Vec<bool>,
}

impl<'a> Plan<'a> {
    pub fn new(f: &'a Function) -> Self {
        let n = f.insts.len();
        let flow = Flow::new(f);
        let mut p = Plan { f, flow, uses: vec![0; n], near: vec![0; n], block_of: vec![NONE; n], time: vec![0; n], hi: vec![], needed: vec![false; n] };
        let mut work = vec![];
        let mut time = 0;
        for &b in &p.flow.order {
            for &v in &f.blocks[b as usize] {
                let op = &f.inst(v).op;
                p.block_of[v.idx()] = b;
                p.time[v.idx()] = time;
                match *op {
                    Op::NonZero(_) | Op::Gone(_) => continue,
                    Op::Load(a) | Op::Store { ptr: a, .. } if p.block_of[a.idx()] == b => p.near[a.idx()] += 1,
                    _ => {}
                }
                op.for_each_operand(|x| p.uses[x.idx()] += 1);
                if let Op::Hi(c) = op {
                    if p.hi.is_empty() {
                        p.hi = vec![NONE; n];
                    }
                    if p.hi[c.idx()] == NONE {
                        p.hi[c.idx()] = v.0;
                    }
                }
                if op.has_effect() {
                    time += 1;
                    p.needed[v.idx()] = true;
                    work.push(v);
                }
            }
        }
        let mut needed = std::mem::take(&mut p.needed);
        while let Some(v) = work.pop() {
            let mut add = |x: Value| {
                if !std::mem::replace(&mut needed[x.idx()], true) {
                    work.push(x);
                }
            };
            match &f.inst(v).op {
                Op::Phi(inputs) => inputs.iter().for_each(|i| add(p.canon(i.1))),
                &Op::Hi(c) => add(c),
                _ => p.for_each_use(v, add),
            }
        }
        p.needed = needed;
        p
    }

    pub fn canon(&self, v: Value) -> Value {
        match self.f.inst(v).op {
            Op::Hi(c) => Value(self.hi[c.idx()]),
            _ => v,
        }
    }
    /// The second result of `v`, if anything reads it.
    pub fn hi_of(&self, v: Value) -> Option<Value> {
        let h = *self.hi.get(v.idx())?;
        (h != NONE && self.needed[h as usize]).then_some(Value(h))
    }
    /// Values made again at each use instead of being kept in a register.
    pub fn free(&self, v: Value) -> bool {
        matches!(self.f.inst(v).op, Op::Const(_) | Op::Undef | Op::SymAddr(_) | Op::Alloca { .. })
    }
    pub fn constant(&self, v: Value) -> Option<u64> {
        match self.f.inst(v).op {
            Op::Const(k) => Some(k),
            _ => None,
        }
    }
    /// A constant that fits a sign-extended 32-bit immediate at its type's width.
    pub fn imm(&self, v: Value) -> Option<i32> {
        let ty = self.f.ty(v);
        if ty.is_xmm() {
            return None;
        }
        let up = 64 - ty.bits();
        i32::try_from((self.constant(v)? << up) as i64 >> up).ok()
    }

    /// The address of the load that a calculation with floats takes from memory as its second
    /// operand, and the first operand.
    pub fn folded(&self, v: Value) -> Option<(Value, Value)> {
        let Op::Bin(op @ (Bin::FAdd | Bin::FSub | Bin::FMul | Bin::FDiv), a, b) = self.f.inst(v).op else { return None };
        if a == b {
            return None;
        }
        let near = |l: Value| match self.f.inst(l).op {
            Op::Load(p) if self.uses[l.idx()] == 1 && self.block_of[l.idx()] == self.block_of[v.idx()] && self.time[l.idx()] == self.time[v.idx()] => Some(p),
            _ => None,
        };
        let swapped = || near(a).filter(|_| matches!(op, Bin::FAdd | Bin::FMul)).map(|p| (p, b));
        near(b).map(|p| (p, a)).or_else(swapped)
    }

    pub fn needs_memory(&self, v: Value) -> bool {
        self.uses[v.idx()] > 0
    }

    /// Whether the condition is computed by its only user, straight into the flags.
    pub fn fused(&self, user: Value, cond: Value) -> bool {
        self.uses[cond.idx()] == 1
            && self.block_of[cond.idx()] == self.block_of[user.idx()]
            && match self.f.inst(cond).op {
                Op::Cmp(c, ..) => !matches!(c, Cmp::FEq | Cmp::FNe),
                Op::Ovf(..) => true,
                _ => false,
            }
    }

    /// The comparisons of a branch on `a & b` or `a | b`, if each can jump on its own; the flag is
    /// set for `&`.
    pub fn tests(&self, user: Value, cond: Value) -> Option<(bool, Vec<Value>)> {
        let Op::Bin(op @ (Bin::And | Bin::Or), ..) = self.f.inst(cond).op else { return None };
        let mut tests = vec![];
        let mut work = vec![cond];
        while let Some(c) = work.pop() {
            match self.f.inst(c).op {
                Op::Bin(o, a, b) if o == op && self.uses[c.idx()] == 1 && self.block_of[c.idx()] == self.block_of[user.idx()] => work.extend([b, a]),
                Op::Cmp(..) if self.fused(user, c) => tests.push(c),
                _ => return None,
            }
            if tests.len() + work.len() > 4 {
                return None;
            }
        }
        Some((op == Bin::And, tests))
    }

    pub fn addr(&self, user: Value, p: Value, index: bool) -> Addr {
        let (mut p, mut disp) = (p, 0i32);
        let base = loop {
            match self.f.inst(p).op {
                Op::Bin(op @ (Bin::Add | Bin::Sub), a, b) => {
                    let k = self.constant(b).and_then(|k| i32::try_from(k as i64).ok());
                    let k = if op == Bin::Sub { k.and_then(i32::checked_neg) } else { k };
                    if let Some(d) = k.and_then(|k| disp.checked_add(k)) {
                        disp = d;
                        p = a;
                        continue;
                    }
                    break Base::Val(p);
                }
                Op::Alloca { align, .. } if align <= 16 => break Base::Frame(p),
                _ => break Base::Val(p),
            }
        };
        if index
            && let Base::Val(p) = base
            && let Op::Bin(Bin::Add, a, b) = self.f.inst(p).op
            && let (a, b) = if self.scaled(b).1 == 0 && self.scaled(a).1 != 0 { (b, a) } else { (a, b) }
            && let (i, scale) = self.scaled(b)
            // A scaled index saves two instructions at each use, so the sum is not worth a register.
            && (scale != 0
                || (self.uses[p.idx()] == 1 || self.uses[p.idx()] <= 3 && self.near[p.idx()] == self.uses[p.idx()])
                    && self.block_of[p.idx()] == self.block_of[user.idx()])
        {
            let base = match self.f.inst(a).op {
                Op::Alloca { align, .. } if align <= 16 => Base::Frame(a),
                _ => Base::Val(a),
            };
            return Addr { base, index: Some((i, scale)), disp };
        }
        Addr { base, index: None, disp }
    }
    fn scaled(&self, v: Value) -> (Value, u8) {
        let (i, s) = match self.f.inst(v).op {
            Op::Bin(Bin::Shl, i, k) => (i, self.constant(k)),
            Op::Bin(Bin::Mul, i, k) => (i, self.constant(k).filter(|k| k.is_power_of_two()).map(|k| k.trailing_zeros() as u64)),
            _ => return (v, 0),
        };
        match s {
            Some(s @ 0..=3) => (i, s as u8),
            _ => (v, 0),
        }
    }

    /// Whether a copy is short enough to do with plain loads and stores.
    pub fn short(&self, len: Value) -> Option<i32> {
        self.constant(len).filter(|&n| n <= 128).map(|n| n as i32)
    }

    /// Calls `u` with each value that `v` reads from a register or slot, looking through what is
    /// folded into it. Not for phis.
    pub fn for_each_use(&self, v: Value, mut u: impl FnMut(Value)) {
        let mut u = |x: Value| {
            if !self.free(x) {
                u(self.canon(x));
            }
        };
        let addr = |p: Value, index: bool, u: &mut dyn FnMut(Value)| {
            let a = self.addr(v, p, index);
            if let Base::Val(b) = a.base {
                u(b);
            }
            if let Some((i, _)) = a.index {
                u(i);
            }
        };
        let cond = |c: Value, u: &mut dyn FnMut(Value)| match self.f.inst(c).op {
            Op::Cmp(_, x, y) | Op::Ovf(_, x, y) if self.fused(v, c) => (u(x), u(y)).0,
            _ => u(c),
        };
        let test = |c: Value, u: &mut dyn FnMut(Value)| match self.tests(v, c) {
            Some((_, tests)) => tests.into_iter().for_each(|c| cond(c, u)),
            None => cond(c, u),
        };
        match &self.f.inst(v).op {
            Op::Bin(..) if let Some((p, x)) = self.folded(v) => {
                addr(p, true, &mut u);
                u(x);
            }
            &Op::Load(p) | &Op::AtomicLoad(p) | &Op::Mark { ptr: p, .. } => addr(p, true, &mut u),
            &Op::Store { ptr, val } | &Op::AtomicStore { ptr, val, fence: false } => {
                addr(ptr, true, &mut u);
                u(val);
            }
            &Op::MemCopy { dst, src, len } if self.short(len).is_some() => {
                addr(dst, false, &mut u);
                addr(src, false, &mut u);
            }
            Op::NonZero(_) | Op::Gone(_) => {}
            &Op::CondBr { cond: c, .. } => test(c, &mut u),
            &Op::Select { cond: c, t, f } => {
                cond(c, &mut u);
                u(t);
                u(f);
            }
            op => op.for_each_operand(u),
        }
    }

    /// Whether the machine code for `v` overwrites the caller-saved registers.
    fn calls(&self, v: Value) -> bool {
        match self.f.inst(v).op {
            Op::Call { .. } | Op::MemMove { .. } | Op::MemSet { .. } | Op::TlsAddr(_) | Op::Raw { .. } => true,
            Op::MemCopy { len, .. } => self.short(len).is_none(),
            _ => false,
        }
    }

    /// Live intervals, and the positions of calls. Instructions are numbered in steps of two; an
    /// operand is live up to its user's position and a result from there, or from one later for
    /// the results of calls.
    pub fn intervals(&self, int: Mask, float: Mask, mut fixed: impl FnMut(Value, &mut dyn FnMut(Value, u8))) -> (Intervals, Vec<i32>) {
        let (f, n) = (self.f, self.f.insts.len());
        let (mut uses, mut phi_uses) = (vec![], vec![]);
        for &b in &self.flow.order {
            for &v in f.blocks[b as usize].iter().filter(|v| self.needed[v.idx()]) {
                match &f.inst(v).op {
                    Op::Phi(inputs) => phi_uses.extend(inputs.iter().filter(|i| !self.free(i.1)).map(|i| (i.0.0, self.canon(i.1).0))),
                    Op::Hi(_) => {}
                    _ => self.for_each_use(v, |x| {
                        if self.def_block(x) != b {
                            uses.push((b, x.0));
                        }
                    }),
                }
            }
        }
        let mut index = vec![];
        let live = LiveOut::solve(f, &self.flow, &uses, &phi_uses, |v| self.def_block(Value(v)), &mut index);
        let mut calls = vec![];
        let mut starts = Vec::with_capacity(self.flow.order.len());
        let mut p = 0;
        for &b in &self.flow.order {
            starts.push(p);
            p += 2;
            for &v in &f.blocks[b as usize] {
                if self.takes_position(v) {
                    if self.calls(v) {
                        calls.push(p);
                    }
                    p += 2;
                }
            }
        }
        let mut ivs = Intervals::new(n);
        let mut number = vec![0u32; f.blocks.len()];
        self.flow.order.iter().enumerate().for_each(|(k, &b)| number[b as usize] = k as u32);
        phi_uses.sort_unstable_by_key(|u| number[u.0 as usize]);
        for (k, &b) in self.flow.order.iter().enumerate().rev() {
            let (from, to, w) = (starts[k], p, self.flow.weight(b));
            for v in live.at_end(b) {
                ivs.add_range(v, from, to);
            }
            while let Some((_, x)) = phi_uses.pop_if(|u| u.0 == b) {
                ivs.uses.push((x, to, w));
            }
            for s in successors(f, b).map(|s| number[s as usize] as usize).filter(|&s| s <= k) {
                ivs.loops.push((starts[s], to, self.flow.weight(self.flow.order[s])));
            }
            let define = |ivs: &mut Intervals, v: Value, at: i32| {
                let ty = f.ty(v);
                ivs.set_from(v.0, at);
                let iv = &mut ivs.iv[v.idx()];
                iv.weight += w;
                iv.store = w;
                iv.allowed = if ty.is_xmm() { float } else { int };
                iv.wide = ty.is_wide();
            };
            for &v in f.blocks[b as usize].iter().rev() {
                if !self.needed[v.idx()] {
                    continue;
                }
                let op = &f.inst(v).op;
                match op {
                    Op::Phi(inputs) => {
                        define(&mut ivs, v, from);
                        for &(pred, x) in inputs.iter().filter(|i| !self.free(i.1)) {
                            let (x, w) = (self.canon(x), self.flow.weight(pred.0));
                            ivs.iv[x.idx()].weight += w;
                            ivs.iv[v.idx()].weight += w;
                            if x != v {
                                ivs.copy(v.0, x.0, w);
                            }
                        }
                        continue;
                    }
                    Op::Param(_) => {
                        define(&mut ivs, v, 0);
                        fixed(v, &mut |x, r| ivs.iv[x.idx()].fixed_hint = r);
                        continue;
                    }
                    _ if !self.takes_position(v) => continue,
                    _ => {}
                }
                p -= 2;
                let call = self.calls(v);
                if let Some(h) = self.hi_of(v) {
                    define(&mut ivs, h, p + call as i32);
                }
                if f.inst(v).ty.is_some() {
                    define(&mut ivs, v, p + call as i32);
                }
                self.for_each_use(v, |x| {
                    ivs.add_range(x.0, from, p);
                    ivs.iv[x.idx()].weight += w;
                    ivs.uses.push((x.0, p, w));
                });
                match op {
                    // Read after the code has overwritten the registers.
                    Op::Raw { outs, .. } => outs.iter().filter(|o| !self.free(o.1)).for_each(|o| {
                        ivs.add_range(self.canon(o.1).0, from, p + 1);
                    }),
                    &Op::Bin(_, x, _) | &Op::Conv(_, x) | &Op::Un(_, x) | &Op::Vec { a: x, .. } if !self.free(x) => {
                        ivs.hint(v.0, self.canon(x).0);
                    }
                    _ => {}
                }
                fixed(v, &mut |x, r| ivs.iv[x.idx()].fixed_hint = r);
            }
            p -= 2;
            debug_assert_eq!(p, from);
        }
        (ivs, calls)
    }
    fn def_block(&self, v: Value) -> u32 {
        match self.f.inst(v).op {
            Op::Hi(c) => self.block_of[c.idx()],
            _ => self.block_of[v.idx()],
        }
    }
    pub fn takes_position(&self, v: Value) -> bool {
        self.needed[v.idx()] && !self.free(v) && !matches!(self.f.inst(v).op, Op::Phi(_) | Op::Hi(_) | Op::Param(_))
    }
}
