//! What is known while a function is written: which values memory has, which constants exist, and
//! whether the place that is written to can be reached. Most of what a simple translation says
//! twice is never written, and nothing is made for code that cannot run.
//!
//! All of this holds within one block, or a chain of blocks that lead only to each other.

use ftl_ir::{Bin, Block, Cmp, Function, Op, Ty as I, Value as V};

use crate::body::F;

#[derive(Clone, Copy)]
struct Entry {
    base: V,
    off: u64,
    ty: I,
    val: V,
}

#[derive(Clone, Default)]
struct State {
    memory: Vec<Entry>,
    consts: Vec<(I, u64, V)>,
    offsets: Vec<(V, u64, V)>,
}

/// Memory of the function itself.
#[derive(Clone, Copy, Default)]
struct Slot {
    read: bool,
    /// Whether its address went somewhere.
    shared: bool,
}

#[derive(Default)]
pub struct Known {
    at: Option<Block>,
    now: State,
    /// For blocks that one branch leads to, what was known there.
    saved: Vec<(Block, State)>,
    /// How many branches lead to each block.
    ways: Vec<u32>,
    /// For each value the address that it is an offset from.
    base: Vec<Option<(V, u64)>>,
    /// The number of each value among the slots, from 1.
    slot: Vec<u32>,
    slots: Vec<Slot>,
    /// The number of slots when the innermost loop began. Older ones can have been shared by what
    /// is written later.
    outside: u32,
}

pub fn mask(ty: I, v: u64) -> u64 {
    match ty.bits() {
        64.. => v,
        n => v & ((1 << n) - 1),
    }
}

/// The value with its sign.
pub fn extend(ty: I, v: u64) -> i64 {
    let up = 64 - ty.bits().min(64);
    ((v << up) as i64) >> up
}

impl Known {
    pub fn base_of(&self, v: V) -> (V, u64) {
        self.base.get(v.idx()).copied().flatten().unwrap_or((v, 0))
    }
    fn slot_of(&self, v: V) -> Option<usize> {
        self.slot.get(v.idx()).filter(|&&s| s != 0).map(|&s| s as usize - 1)
    }
    /// Whether only the function itself can change this.
    fn is_private(&self, base: V) -> bool {
        self.slot_of(base).is_some_and(|s| !self.slots[s].shared && s as u32 >= self.outside)
    }
    pub fn share(&mut self, v: V) {
        let (b, _) = self.base_of(v);
        if let Some(s) = self.slot_of(b) {
            self.slots[s].shared = true;
        }
    }
    /// Something else may have changed any memory that it can reach.
    fn clobber(&mut self) {
        let mut all = std::mem::take(&mut self.now.memory);
        all.retain(|e| self.is_private(e.base));
        self.now.memory = all;
    }
    fn changed(&mut self, base: V, off: u64, size: u64) {
        if !self.is_private(base) {
            self.clobber();
        }
        self.now.memory.retain(|e| e.base != base || e.off >= off + size || off >= e.off + e.ty.size() as u64);
    }
    fn way(&mut self, b: Block) {
        if self.ways.len() <= b.idx() {
            self.ways.resize(b.idx() + 1, 0);
        }
        self.ways[b.idx()] += 1;
    }
    fn ways(&self, b: Block) -> u32 {
        self.ways.get(b.idx()).copied().unwrap_or(0)
    }
    /// Takes out memory that is written and never read.
    pub fn sweep(&self, f: &mut Function) {
        if self.slots.iter().all(|s| s.read || s.shared) {
            return;
        }
        let unused = |v: V| self.slot_of(self.base_of(v).0).is_some_and(|s| !self.slots[s].read && !self.slots[s].shared);
        for b in 0..f.blocks.len() {
            let mut list = std::mem::take(&mut f.blocks[b]);
            list.retain(|&v| match f.insts[v.idx()].op {
                Op::Store { ptr, .. } => !unused(ptr),
                Op::MemCopy { dst, .. } | Op::MemSet { dst, .. } => !unused(dst),
                Op::Alloca { .. } | Op::Bin(..) => !unused(v),
                _ => true,
            });
            f.blocks[b] = list;
        }
    }
}

impl F<'_, '_> {
    /// Forgets what holds only in the block before.
    fn sync(&mut self) {
        if self.known.at != Some(self.at) {
            self.known.at = Some(self.at);
            self.known.now.memory.clear();
            self.known.now.consts.clear();
            self.known.now.offsets.clear();
        }
    }
    /// Goes on in a block that nothing here leads to.
    pub fn begin(&mut self, b: Block) {
        self.known.way(b);
        self.at = b;
    }
    /// Goes on in a block that only the current one leads to.
    pub fn enter(&mut self, b: Block) {
        self.at = b;
        if self.known.ways(b) <= 1 {
            self.known.at = Some(b);
        }
    }
    /// Goes on in a block that was branched to earlier.
    pub fn resume(&mut self, b: Block) {
        self.at = b;
        if let Some(k) = self.known.saved.iter().rposition(|s| s.0 == b) {
            let (_, state) = self.known.saved.swap_remove(k);
            if self.known.ways(b) == 1 {
                self.known.now = state;
                self.known.at = Some(b);
            }
        }
    }
    /// Whether nothing leads to the current block.
    pub fn is_dead(&self) -> bool {
        self.at != Block(1) && self.known.ways(self.at) == 0
    }
    pub fn is_reached(&self, b: Block) -> bool {
        self.known.ways(b) > 0
    }
    /// Notes that a loop begins; the result goes to `end_loop`.
    pub fn begin_loop(&mut self) -> u32 {
        std::mem::replace(&mut self.known.outside, self.known.slots.len() as u32)
    }
    pub fn end_loop(&mut self, old: u32) {
        self.known.outside = old;
    }

    pub fn emit(&mut self, op: Op, ty: I) -> V {
        self.note(&op);
        self.f.push(self.at, op, Some(ty))
    }
    pub fn effect(&mut self, op: Op) {
        self.note(&op);
        self.f.push(self.at, op, None);
    }
    /// What an operation that is not handled below does to what is known.
    pub fn note(&mut self, op: &Op) {
        self.sync();
        let k = &mut self.known;
        op.for_each_operand(|v| k.share(v));
        match op {
            Op::Const(_)
            | Op::Bin(..)
            | Op::Cmp(..)
            | Op::Conv(..)
            | Op::Un(..)
            | Op::Select { .. }
            | Op::Hi(_)
            | Op::SymAddr(_)
            | Op::Ovf(..)
            | Op::Vec { .. }
            | Op::Ret(_)
            | Op::Unreachable => {}
            _ => k.clobber(),
        }
    }
    pub fn const_of(&self, v: V) -> Option<u64> {
        match self.f.inst(v).op {
            Op::Const(n) => Some(n),
            _ => None,
        }
    }
    pub fn int(&mut self, ty: I, v: u64) -> V {
        self.sync();
        if let Some(c) = self.known.now.consts.iter().find(|c| c.1 == v && c.0 == ty) {
            return c.2;
        }
        let c = self.f.push(self.at, Op::Const(v), Some(ty));
        if self.known.now.consts.len() < 32 {
            self.known.now.consts.push((ty, v, c));
        }
        c
    }
    pub fn bin(&mut self, op: Bin, a: V, b: V) -> V {
        let ty = self.f.ty(a);
        if !ty.is_float()
            && let Some(y) = self.const_of(b)
        {
            if let Some(x) = self.const_of(a) {
                let r = match op {
                    Bin::Add => Some(x.wrapping_add(y)),
                    Bin::Sub => Some(x.wrapping_sub(y)),
                    Bin::Mul => Some(x.wrapping_mul(y)),
                    Bin::And => Some(x & y),
                    Bin::Or => Some(x | y),
                    Bin::Xor => Some(x ^ y),
                    _ => None,
                };
                if let Some(r) = r {
                    return self.int(ty, mask(ty, r));
                }
            }
            if y == 0 && matches!(op, Bin::Add | Bin::Sub | Bin::Or | Bin::Xor) || y == 1 && op == Bin::Mul {
                return a;
            }
        }
        self.emit(Op::Bin(op, a, b), ty)
    }
    pub fn cmp(&mut self, op: Cmp, a: V, b: V) -> V {
        let ty = self.f.ty(a);
        if !ty.is_float()
            && let (Some(x), Some(y)) = (self.const_of(a), self.const_of(b))
        {
            let (x, y, s, t) = (mask(ty, x), mask(ty, y), extend(ty, x), extend(ty, y));
            let r = match op {
                Cmp::Eq => Some(x == y),
                Cmp::Ne => Some(x != y),
                Cmp::Ult => Some(x < y),
                Cmp::Ule => Some(x <= y),
                Cmp::Ugt => Some(x > y),
                Cmp::Uge => Some(x >= y),
                Cmp::Slt => Some(s < t),
                Cmp::Sle => Some(s <= t),
                Cmp::Sgt => Some(s > t),
                Cmp::Sge => Some(s >= t),
                #[allow(unreachable_patterns)]
                _ => None,
            };
            if let Some(r) = r {
                return self.int(I::I8, r as u64);
            }
        }
        self.emit(Op::Cmp(op, a, b), I::I8)
    }
    pub fn offset(&mut self, p: V, n: u64) -> V {
        if n == 0 {
            return p;
        }
        let (base, off) = self.known.base_of(p);
        let off = off.wrapping_add(n);
        self.sync();
        if let Some(o) = self.known.now.offsets.iter().rev().find(|o| o.0 == base && o.1 == off) {
            return o.2;
        }
        let c = self.int(I::I64, off);
        let v = self.f.push(self.at, Op::Bin(Bin::Add, base, c), Some(I::I64));
        if self.known.base.len() <= v.idx() {
            self.known.base.resize(v.idx() + 1, None);
        }
        self.known.base[v.idx()] = Some((base, off));
        let list = &mut self.known.now.offsets;
        if list.len() >= 32 {
            list.drain(..16);
        }
        list.push((base, off, v));
        v
    }
    pub fn alloca(&mut self, size: u64, align: u32) -> V {
        let v = self.f.push(Block(0), Op::Alloca { size, align: align.max(1) }, Some(I::I64));
        let k = &mut self.known;
        k.slots.push(Slot::default());
        if k.slot.len() <= v.idx() {
            k.slot.resize(v.idx() + 1, 0);
        }
        k.slot[v.idx()] = k.slots.len() as u32;
        if let Some(p) = &mut self.poll {
            p.live.push(v);
            if size > ftl_opt::OWN {
                p.made.push(v);
            }
        }
        v
    }
    pub fn load(&mut self, p: V, ty: I) -> V {
        self.sync();
        let k = &mut self.known;
        let (base, off) = k.base_of(p);
        if let Some(e) = k.now.memory.iter().find(|e| e.base == base && e.off == off && e.ty == ty) {
            return e.val;
        }
        if let Some(s) = k.slot_of(base) {
            k.slots[s].read = true;
        }
        let val = self.f.push(self.at, Op::Load(p), Some(ty));
        self.remember(Entry { base, off, ty, val });
        val
    }
    pub fn store(&mut self, p: V, v: V) {
        self.sync();
        let ty = self.f.ty(v);
        self.known.share(v);
        let (base, off) = self.known.base_of(p);
        self.known.changed(base, off, ty.size() as u64);
        self.f.push(self.at, Op::Store { ptr: p, val: v }, None);
        self.remember(Entry { base, off, ty, val: v });
    }
    fn remember(&mut self, e: Entry) {
        let m = &mut self.known.now.memory;
        if m.len() >= 48 {
            m.drain(..16);
        }
        m.push(e);
    }
    pub fn copy(&mut self, dst: V, src: V, size: u64) {
        if size == 0 || dst == src {
            return;
        }
        let len = self.word(size);
        let k = &mut self.known;
        let ((to, at), (from, start)) = (k.base_of(dst), k.base_of(src));
        if let Some(s) = k.slot_of(from) {
            k.slots[s].read = true;
        }
        k.changed(to, at, size);
        // What is known about the source holds for the copy.
        let same: Vec<Entry> =
            k.now.memory.iter().filter(|e| e.base == from && e.off >= start && e.off + e.ty.size() as u64 <= start + size).copied().collect();
        self.f.push(self.at, Op::MemCopy { dst, src, len }, None);
        for e in same {
            self.remember(Entry { base: to, off: e.off - start + at, ..e });
        }
    }
    pub fn br(&mut self, to: Block) {
        if !self.is_dead() {
            self.known.way(to);
        }
        self.f.push(self.at, Op::Br(to), None);
    }
    /// A branch where `t` goes on after `f` is written.
    pub fn fork(&mut self, cond: V, t: Block, f: Block) {
        if !self.is_dead() && self.const_of(cond).is_none() {
            self.sync();
            let state = self.known.now.clone();
            self.known.saved.push((t, state));
        }
        self.cond_br(cond, t, f);
    }
    pub fn cond_br(&mut self, cond: V, t: Block, f: Block) {
        self.sync();
        if let Some(c) = self.const_of(cond) {
            let to = if c != 0 { t } else { f };
            if self.known.ways(to) == 0 && !self.is_dead() {
                let state = self.known.now.clone();
                self.known.saved.push((to, state));
            }
            return self.br(to);
        }
        if !self.is_dead() {
            if self.known.ways(f) == 0 {
                let state = self.known.now.clone();
                self.known.saved.push((f, state));
            }
            self.known.way(t);
            self.known.way(f);
        }
        self.f.push(self.at, Op::CondBr { cond, t, f }, None);
    }
}
