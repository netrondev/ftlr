//! Folding, common subexpressions, and forwarding of stores and loads, in one walk down the
//! dominator tree. Covers the scalar parts of FTLC's `ir/simplify.cpp`, `ir/lvn.cpp`,
//! `ir/dse.cpp` and `ir/branches.cpp`.

use crate::cfg::{Graph, NONE, last};
use crate::util::{Map, Subst, mask, signed};
use ftl_ir::*;

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct Key {
    op: u32,
    ty: u8,
    a: u32,
    b: u32,
    c: u32,
}

/// What is known about 1 to 16 bytes of memory at this point of the walk.
#[derive(Clone)]
struct Known {
    base: Value,
    at: i64,
    size: u32,
    val: Value,
    /// The store that put it there, while nothing may have read it.
    store: Option<Value>,
}
const MAX_KNOWN: usize = 48;

struct Pass<'a> {
    m: &'a Module,
    f: &'a mut Function,
    subst: Subst,
    table: Map<Key, Value>,
    undo: Vec<(Key, Option<Value>)>,
    /// Values that a branch above has settled.
    facts: Vec<(Value, Value)>,
    /// Pointers that are not null here.
    nonzero: Vec<Value>,
    consts: Map<(Ty, u64), Value>,
    syms: Map<Sym, Value>,
    /// Constants and symbol addresses, for the start of the function.
    front: Vec<Value>,
    memory: Vec<Known>,
    /// `SHARED`, `LENT` or `PRIVATE` for each local.
    kinds: Vec<u8>,
    /// The local that each address is in.
    root: Vec<u32>,
    out: Vec<Value>,
}

/// Returns whether a branch was folded or a phi removed, so that another round may find more.
pub fn simplify(f: &mut Function, m: &Module) -> bool {
    let g = Graph::new(f);
    let idom = g.dominators();
    let n = g.order.len();
    // Children of each block in the dominator tree, as linked lists over positions in `order`.
    let (mut child, mut sibling) = (vec![NONE; n], vec![NONE; n]);
    for k in (1..n).rev() {
        let d = idom[k] as usize;
        sibling[k] = child[d];
        child[d] = k as u32;
    }
    let (kinds, root) = private_locals(f, &g, m);
    let subst = Subst::new(f.insts.len());
    let mut p = Pass {
        m,
        f,
        subst,
        table: Map::default(),
        undo: vec![],
        facts: vec![],
        nonzero: vec![],
        consts: Map::default(),
        syms: Map::default(),
        front: vec![],
        memory: vec![],
        kinds,
        root,
        out: vec![],
    };
    let mut again = false;
    // Of what the first block leads to, all but this one is for panics: also where several of those
    // ways meet. The first block no longer comes before them once this is put into another function.
    let body = match last(p.f, g.order[0]) {
        Op::Pads { body, .. } => Some(body.0),
        _ => None,
    };
    // While in a block for panics, what there was before it: only memory counts there.
    let mut outside = None;
    // (block, its next child, lengths of `undo` and `facts` before it)
    let mut stack: Vec<(u32, u32, usize, usize, usize)> = vec![];
    let mut enter = Some(0u32);
    let mut previous = NONE;
    // What is known at the end of blocks with more than one way on.
    let mut ends: Map<u32, Vec<Known>> = Map::default();
    loop {
        if let Some(k) = enter.take() {
            let b = g.order[k as usize];
            stack.push((k, child[k as usize], p.undo.len(), p.facts.len(), p.nonzero.len()));
            match *g.preds(b) {
                _ if k != 0 && idom[k as usize] == 0 && body.is_some_and(|x| x != b) => {
                    p.memory.clear();
                    outside = Some((k, std::mem::take(&mut p.table)));
                }
                [q] => {
                    if q != previous {
                        p.memory.clear();
                        if let Some(known) = ends.get(&q) {
                            p.memory.extend(known.iter().cloned());
                        }
                    }
                    p.assume_edge(q, b);
                }
                _ => p.memory.clear(),
            }
            again |= p.block(b);
            // The end of a block has set each `store` to `None`.
            if !p.memory.is_empty() && matches!(last(p.f, b), Op::CondBr { .. } | Op::Switch { .. }) {
                ends.insert(b, p.memory.clone());
            }
            previous = b;
        }
        let Some(top) = stack.last_mut() else { break };
        if top.1 != NONE {
            enter = Some(top.1);
            top.1 = sibling[top.1 as usize];
            continue;
        }
        let (k, _, undo, facts, nonzero) = stack.pop().unwrap();
        p.nonzero.truncate(nonzero);
        p.facts.truncate(facts);
        for (k, old) in p.undo.drain(undo..).rev() {
            match old {
                Some(v) => p.table.insert(k, v),
                None => p.table.remove(&k),
            };
        }
        if outside.as_ref().is_some_and(|o| o.0 == k) {
            p.table = outside.take().unwrap().1;
        }
    }
    let Pass { f, mut subst, mut front, .. } = p;
    front.append(&mut f.blocks[0]);
    f.blocks[0] = front;
    for b in &f.blocks {
        for v in b {
            f.insts[v.idx()].op.for_each_operand_mut(|x| *x = subst.find(*x));
        }
    }
    again
}

/// The address of a local leaves the function's own loads, stores and copies, or it is no local.
pub const SHARED: u8 = 0;
/// It goes to calls that do not keep it, and only these see the local.
pub const LENT: u8 = 1;
/// It does not leave them, but the code for panics uses the local.
pub const PANICS: u8 = 2;
pub const PRIVATE: u8 = 3;

pub struct Locals {
    /// Which of these holds for each value.
    pub kinds: Vec<u8>,
    /// The local that each address is in.
    pub root: Vec<u32>,
}
/// The root of an address that may be in any local.
pub const ANY: u32 = NONE - 1;
/// What an address is in, also for values that are newer than `root`.
pub fn root_of(f: &Function, root: &[u32], v: Value) -> u32 {
    let derived = || matches!(f.inst(v).op, Op::Bin(..) | Op::Phi(_) | Op::Select { .. });
    root.get(v.idx()).copied().unwrap_or_else(|| if derived() { ANY } else { NONE })
}
/// Whether these may be in the same object.
pub fn same_object(f: &Function, root: &[u32], private: impl Fn(u32) -> bool, a: Value, b: Value) -> bool {
    match (root_of(f, root, a), root_of(f, root, b)) {
        (ANY, _) | (_, ANY) => true,
        (NONE, NONE) => !(matches!(f.inst(a).op, Op::SymAddr(_)) && matches!(f.inst(b).op, Op::SymAddr(_))),
        (NONE, l) => !private(l) && !matches!(f.inst(a).op, Op::SymAddr(_)),
        (l, NONE) => !private(l) && !matches!(f.inst(b).op, Op::SymAddr(_)),
        (k, l) => k == l,
    }
}

/// Whether a call with these arguments may use what is at an address, or before or behind it.
pub fn sees(f: &Function, kinds: &[u8], root: &[u32], args: &[Value], base: Value) -> bool {
    match kinds.get(base.idx()) {
        None | Some(&SHARED) => true,
        Some(&LENT) => args.iter().any(|&a| matches!(root_of(f, root, a), r if r == base.0 || r == ANY)),
        _ => false,
    }
}

pub fn escapes(f: &Function, g: &Graph, m: &Module) -> Locals {
    let (mut kinds, of) = private_locals(f, g, m);
    let Op::Pads { pads, .. } = last(f, 0) else { return Locals { kinds, root: of } };
    // What is reached from the pads, and the addresses used there.
    let mut seen = vec![false; f.blocks.len()];
    let mut work: Vec<u32> = pads.iter().map(|p| p.0.0).collect();
    let mut root: Vec<u32> = (0..f.insts.len() as u32).collect();
    for &v in g.order.iter().flat_map(|&b| &f.blocks[b as usize]) {
        if let Op::Bin(Bin::Add | Bin::Sub, p, _) = f.inst(v).op {
            root[v.idx()] = root[p.idx()];
        }
    }
    while let Some(b) = work.pop() {
        if std::mem::replace(&mut seen[b as usize], true) {
            continue;
        }
        for &v in &f.blocks[b as usize] {
            f.inst(v).op.for_each_operand(|x| {
                let k = &mut kinds[root[x.idx()] as usize];
                *k = (*k).min(PANICS);
            });
        }
        last(f, b).for_each_successor(|s| work.push(s.0));
    }
    Locals { kinds, root: of }
}

/// Where the addresses of locals go, but for `PANICS`, and the local that each address is in.
fn private_locals(f: &Function, g: &Graph, m: &Module) -> (Vec<u8>, Vec<u32>) {
    let mut private = vec![SHARED; f.insts.len()];
    let mut root = vec![NONE; f.insts.len()];
    if !f.blocks[0].iter().any(|&v| matches!(f.inst(v).op, Op::Alloca { .. })) {
        return (private, root);
    }
    for &v in &f.blocks[0] {
        if let Op::Alloca { .. } = f.inst(v).op {
            root[v.idx()] = v.0;
            private[v.idx()] = PRIVATE;
        }
    }
    for &b in &g.order {
        for &v in &f.blocks[b as usize] {
            let mut leak = |x: Value| {
                if root[x.idx()] != NONE {
                    private[root[x.idx()] as usize] = SHARED;
                }
            };
            match f.inst(v).op {
                Op::Bin(Bin::Add | Bin::Sub, p, k) if root[k.idx()] == NONE => root[v.idx()] = root[p.idx()],
                // What comes round a loop is not known yet.
                Op::Load(_) | Op::Cmp(..) | Op::NonZero(_) | Op::Phi(_) => {}
                Op::Store { val, .. } => leak(val),
                Op::MemCopy { len, .. } | Op::MemSet { len, .. } => leak(len),
                Op::Call { ref callee, ref sig, ref args, .. } if args.iter().any(|x| root[x.idx()] != NONE) => {
                    let lent = crate::lend::lent_to(m, callee, sig);
                    let is_lent = |k: usize| k < 32 && lent >> k & 1 == 1;
                    args.iter().enumerate().filter(|a| !is_lent(a.0)).for_each(|a| leak(*a.1));
                    if let Callee::Ptr(p) = *callee {
                        leak(p);
                    }
                    for (_, x) in args.iter().enumerate().filter(|a| is_lent(a.0) && root[a.1.idx()] != NONE) {
                        let k = &mut private[root[x.idx()] as usize];
                        *k = (*k).min(LENT);
                    }
                }
                ref op => op.for_each_operand(leak),
            }
        }
    }
    // An address that a phi gives may be in any local that went into one.
    for &b in &g.order {
        for &v in f.blocks[b as usize].iter().take_while(|v| matches!(f.inst(**v).op, Op::Phi(_))) {
            f.inst(v).op.for_each_operand(|x| {
                if root[x.idx()] < ANY {
                    private[root[x.idx()] as usize] = SHARED;
                }
            });
        }
    }
    (private, root)
}

pub fn cmp_eval(op: Cmp, ty: Ty, a: u64, b: u64) -> bool {
    let (x, y) = (signed(ty, a), signed(ty, b));
    let (a, b) = (a & mask(ty), b & mask(ty));
    match op {
        Cmp::Eq => a == b,
        Cmp::Ne => a != b,
        Cmp::Slt => x < y,
        Cmp::Sle => x <= y,
        Cmp::Sgt => x > y,
        Cmp::Sge => x >= y,
        Cmp::Ult => a < b,
        Cmp::Ule => a <= b,
        Cmp::Ugt => a > b,
        Cmp::Uge => a >= b,
        _ => {
            let get = |k: u64| if ty == Ty::F32 { f32::from_bits(k as u32) as f64 } else { f64::from_bits(k) };
            let (x, y) = (get(a), get(b));
            match op {
                Cmp::FEq => x == y,
                Cmp::FNe => x != y,
                Cmp::FLt => x < y,
                Cmp::FLe => x <= y,
                Cmp::FGt => x > y,
                _ => x >= y,
            }
        }
    }
}
pub fn cmp_not(op: Cmp) -> Option<Cmp> {
    Some(match op {
        Cmp::Eq => Cmp::Ne,
        Cmp::Ne => Cmp::Eq,
        Cmp::Slt => Cmp::Sge,
        Cmp::Sge => Cmp::Slt,
        Cmp::Sle => Cmp::Sgt,
        Cmp::Sgt => Cmp::Sle,
        Cmp::Ult => Cmp::Uge,
        Cmp::Uge => Cmp::Ult,
        Cmp::Ule => Cmp::Ugt,
        Cmp::Ugt => Cmp::Ule,
        Cmp::FEq => Cmp::FNe,
        Cmp::FNe => Cmp::FEq,
        _ => return None,
    })
}
fn cmp_swap(op: Cmp) -> Cmp {
    match op {
        Cmp::Slt => Cmp::Sgt,
        Cmp::Sgt => Cmp::Slt,
        Cmp::Sle => Cmp::Sge,
        Cmp::Sge => Cmp::Sle,
        Cmp::Ult => Cmp::Ugt,
        Cmp::Ugt => Cmp::Ult,
        Cmp::Ule => Cmp::Uge,
        Cmp::Uge => Cmp::Ule,
        Cmp::FLt => Cmp::FGt,
        Cmp::FGt => Cmp::FLt,
        Cmp::FLe => Cmp::FGe,
        Cmp::FGe => Cmp::FLe,
        c => c,
    }
}

fn bin_eval(op: Bin, ty: Ty, a: u64, b: u64) -> Option<u64> {
    let (x, y) = (signed(ty, a), signed(ty, b));
    let (a, b) = (a & mask(ty), b & mask(ty));
    let n = ty.bits() as u64;
    let r = match op {
        Bin::Add => a.wrapping_add(b),
        Bin::Sub => a.wrapping_sub(b),
        Bin::Mul => a.wrapping_mul(b),
        Bin::And => a & b,
        Bin::Or => a | b,
        Bin::Xor => a ^ b,
        Bin::UDiv if b != 0 => a / b,
        Bin::URem if b != 0 => a % b,
        Bin::SDiv if y != 0 && (y != -1 || x != signed(ty, 1 << (n - 1))) => (x / y) as u64,
        Bin::SRem if y != 0 && y != -1 => (x % y) as u64,
        Bin::Shl if b < n => a << b,
        Bin::Shr if b < n => a >> b,
        Bin::Sar if b < n => (x >> b) as u64,
        Bin::Rotl if b < n => {
            if b == 0 {
                a
            } else {
                a << b | a >> (n - b)
            }
        }
        Bin::Rotr if b < n => {
            if b == 0 {
                a
            } else {
                a >> b | a << (n - b)
            }
        }
        Bin::UMulHi => ((a as u128 * b as u128) >> 64) as u64,
        _ => return None,
    };
    Some(r & mask(ty))
}
fn commutes(op: Bin) -> bool {
    matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor | Bin::UMulHi | Bin::FAdd | Bin::FMul)
}

impl Pass<'_> {
    fn konst(&mut self, ty: Ty, k: u64) -> Value {
        let k = k & mask(ty);
        if let Some(&v) = self.consts.get(&(ty, k)) {
            return v;
        }
        let v = self.make(Op::Const(k), Some(ty));
        self.front.push(v);
        self.consts.insert((ty, k), v);
        v
    }
    fn bool(&mut self, b: bool) -> Value {
        self.konst(Ty::I8, b as u64)
    }
    fn make(&mut self, op: Op, ty: Option<Ty>) -> Value {
        self.f.insts.push(Inst { op, ty });
        Value(self.f.insts.len() as u32 - 1)
    }
    /// Adds an instruction here, or finds a value equal to it.
    fn emit(&mut self, op: Op, ty: Ty) -> Value {
        let v = self.make(op, Some(ty));
        self.inst(v);
        self.subst.find(v)
    }
    fn op(&self, v: Value) -> &Op {
        &self.f.insts[v.idx()].op
    }
    fn c(&self, v: Value) -> Option<u64> {
        match *self.op(v) {
            Op::Const(k) => Some(k & mask(self.f.ty(v))),
            _ => None,
        }
    }
    fn is_bool(&self, v: Value, depth: u32) -> bool {
        match *self.op(v) {
            Op::Cmp(..) | Op::Ovf(..) | Op::Const(0 | 1) => true,
            Op::Hi(c) => matches!(self.op(c), Op::CmpXchg { .. }),
            Op::Bin(Bin::And | Bin::Or | Bin::Xor, a, b) => depth > 0 && self.is_bool(a, depth - 1) && self.is_bool(b, depth - 1),
            _ => false,
        }
    }

    // Facts from branches.

    fn assume_edge(&mut self, from: u32, to: u32) {
        let end = *self.f.blocks[from as usize].last().unwrap();
        match *self.op(end) {
            Op::CondBr { cond, t, f } if t != f => {
                let cond = self.subst.find(cond);
                self.assume(cond, t.0 == to, 4);
            }
            Op::Switch { on, ref cases, default } if default.0 != to => {
                let mut to_here = cases.iter().filter(|c| c.1.0 == to);
                if let (Some(&(k, _)), None) = (to_here.next(), to_here.next()) {
                    let on = self.subst.find(on);
                    let k = self.konst(self.f.ty(on), k);
                    self.facts.push((on, k));
                }
            }
            _ => {}
        }
    }
    fn assume(&mut self, c: Value, truth: bool, depth: u32) {
        if self.c(c).is_some() {
            return;
        }
        if truth && !self.is_bool(c, 2) {
            return; // only known not to be 0
        }
        let k = self.bool(truth);
        self.facts.push((c, k));
        match *self.op(c) {
            Op::Bin(Bin::And, a, b) if truth && depth > 0 => {
                self.assume(a, true, depth - 1);
                self.assume(b, true, depth - 1);
            }
            Op::Bin(Bin::Or, a, b) if !truth && depth > 0 => {
                self.assume(a, false, depth - 1);
                self.assume(b, false, depth - 1);
            }
            Op::Cmp(op, a, b) if !op.is_float() => {
                let (a, b) = (self.subst.find(a), self.subst.find(b));
                let op = if truth { op } else { cmp_not(op).unwrap() };
                if op == Cmp::Eq && self.c(b).is_some() {
                    self.facts.push((a, b));
                }
                use Cmp::*;
                let (yes, no): (&[Cmp], &[Cmp]) = match op {
                    Eq => (&[Eq, Sle, Sge, Ule, Uge], &[Ne, Slt, Sgt, Ult, Ugt]),
                    Ne => (&[Ne], &[Eq]),
                    Slt => (&[Slt, Sle, Ne], &[Sge, Sgt, Eq]),
                    Sgt => (&[Sgt, Sge, Ne], &[Sle, Slt, Eq]),
                    Ult => (&[Ult, Ule, Ne], &[Uge, Ugt, Eq]),
                    Ugt => (&[Ugt, Uge, Ne], &[Ule, Ult, Eq]),
                    Sle => (&[Sle], &[Sgt]),
                    Sge => (&[Sge], &[Slt]),
                    Ule => (&[Ule], &[Ugt]),
                    _ => (&[Uge], &[Ult]),
                };
                for (ops, truth) in [(yes, true), (no, false)] {
                    let k = self.bool(truth);
                    for &op in ops {
                        let (op, a, b) = self.order_cmp(op, a, b);
                        let key = Key { op: 0x300 | op as u32, ty: self.f.ty(a) as u8, a: a.0, b: b.0, c: 0 };
                        let old = self.table.insert(key, k);
                        self.undo.push((key, old));
                    }
                }
            }
            _ => {}
        }
    }
    /// One form for `a < b` and `b > a`; constants go right.
    fn order_cmp(&self, op: Cmp, a: Value, b: Value) -> (Cmp, Value, Value) {
        let swap = match (self.c(a), self.c(b)) {
            (Some(_), None) => true,
            (None, Some(_)) => false,
            _ => matches!(op, Cmp::Sgt | Cmp::Sge | Cmp::Ugt | Cmp::Uge) || (matches!(op, Cmp::Eq | Cmp::Ne) && a > b),
        };
        if swap && !op.is_float() { (cmp_swap(op), b, a) } else { (op, a, b) }
    }

    fn block(&mut self, b: u32) -> bool {
        let insts = std::mem::take(&mut self.f.blocks[b as usize]);
        self.out = Vec::with_capacity(insts.len());
        let mut again = false;
        for &v in &insts {
            if let Op::Phi(inputs) = &mut self.f.insts[v.idx()].op {
                inputs.iter_mut().for_each(|i| i.1 = self.subst.find(i.1));
                let mut one = None;
                let same = inputs.iter().all(|i| i.1 == v || *one.get_or_insert(i.1) == i.1);
                if let (true, Some(x)) = (same, one) {
                    self.subst.set(v, x);
                    again = true;
                    continue;
                }
                let twin = self.out.iter().rev().take(8).copied().find(|&o| self.f.insts[o.idx()].op == self.f.insts[v.idx()].op);
                match twin {
                    Some(o) if self.f.ty(o) == self.f.ty(v) => self.subst.set(v, o),
                    _ => self.out.push(v),
                }
                continue;
            }
            self.inst(v);
        }
        let end = *insts.last().unwrap();
        let settled = match *self.op(end) {
            Op::CondBr { cond, .. } => self.c(cond).is_some(),
            Op::Switch { on, .. } => self.c(on).is_some(),
            _ => false,
        };
        self.f.blocks[b as usize] = std::mem::take(&mut self.out);
        again | settled
    }

    fn inst(&mut self, v: Value) {
        let mut op = std::mem::replace(&mut self.f.insts[v.idx()].op, Op::Undef);
        op.for_each_operand_mut(|x| {
            *x = self.subst.find(*x);
            if let Some(k) = self.facts.iter().rev().take(16).find(|k| k.0 == *x) {
                *x = k.1;
            }
        });
        let ty = self.f.insts[v.idx()].ty;
        self.f.insts[v.idx()].op = op;
        match self.f.insts[v.idx()].op {
            Op::Const(k) => {
                let x = self.konst(ty.unwrap(), k);
                return self.subst.set(v, x);
            }
            Op::SymAddr(s) => {
                let x = *self.syms.entry(s).or_insert_with(|| {
                    self.front.push(v);
                    v
                });
                return self.subst.set(v, x);
            }
            _ => {}
        }
        if let Some(x) = self.fold(v, ty) {
            debug_assert_ne!(x, v);
            return self.subst.set(v, x);
        }
        if let Some(key) = self.key(v) {
            if let Some(&x) = self.table.get(&key) {
                return self.subst.set(v, x);
            }
            self.table.insert(key, v);
            self.undo.push((key, None));
        } else if self.memory(v) {
            return;
        }
        self.out.push(v);
    }

    fn key(&self, v: Value) -> Option<Key> {
        let k = |op: u32, a: Value, b: u32, c: u32| Some(Key { op, ty: self.f.insts[v.idx()].ty.unwrap() as u8, a: a.0, b, c });
        match *self.op(v) {
            Op::Bin(o, a, b) => k(0x100 | o as u32, a, b.0, 0),
            Op::Un(o, a) => k(0x200 | o as u32, a, 0, 0),
            Op::Cmp(o, a, b) => Some(Key { op: 0x300 | o as u32, ty: self.f.ty(a) as u8, a: a.0, b: b.0, c: 0 }),
            Op::Conv(o, a) => k(0x400 | o as u32, a, 0, 0),
            Op::Ovf(o, a, b) => k(0x500 | o as u32, a, b.0, 0),
            Op::Select { cond, t, f } => k(0x600, cond, t.0, f.0),
            Op::TlsAddr(s) => k(0x700, Value(s.0), 0, 0),
            Op::Vec { code: c, a, b } => {
                let bits = |x: Option<u8>| x.map_or(0, |x| x as u32 + 1);
                let op = 0x800 | (c.prefix as u32) << 12 | (c.map as u32) << 20 | bits(c.ext) << 24;
                k(op, a, b.map_or(NONE, |b| b.0), (c.op as u32) << 16 | bits(c.imm))
            }
            _ => None,
        }
    }

    // Memory.

    fn place(&self, p: Value) -> (Value, i64) {
        match *self.op(p) {
            Op::Bin(Bin::Add, b, k) if let Op::Const(k) = *self.op(k) => (b, k as i64),
            _ => (p, 0),
        }
    }
    /// Whether this is an address in a local variable, or right behind it.
    fn in_local(&self, p: Value) -> bool {
        let (b, at) = self.place(p);
        matches!(*self.op(b), Op::Alloca { size, .. } if (0..=size as i64).contains(&at))
    }
    /// Whether two places may share a byte. A size of `None` is not known.
    fn meets(&self, a: (Value, i64), n: Option<u64>, k: &Known) -> bool {
        if a.0 == k.base {
            return a.1 < k.at + k.size as i64 && n.is_none_or(|n| k.at < a.1.saturating_add_unsigned(n));
        }
        same_object(self.f, &self.root, |l| self.kinds[l as usize] != SHARED, a.0, k.base)
    }
    fn reads(&mut self, a: (Value, i64), n: Option<u64>) {
        for i in 0..self.memory.len() {
            if self.memory[i].store.is_some() && self.meets(a, n, &self.memory[i]) {
                self.memory[i].store = None;
            }
        }
    }
    fn writes(&mut self, a: (Value, i64), n: Option<u64>) {
        let mut memory = std::mem::take(&mut self.memory);
        memory.retain(|k| !self.meets(a, n, k));
        self.memory = memory;
    }
    fn learn(&mut self, k: Known) {
        if self.memory.len() == MAX_KNOWN {
            self.memory.remove(0);
        }
        self.memory.push(k);
    }

    /// What a load from data that never changes gives; for more than 8 bytes, only 0 is told from
    /// the rest.
    fn constant_data(&self, base: Value, at: i64, size: u32) -> Option<u64> {
        let Op::SymAddr(s) = *self.op(base) else { return None };
        let sym = &self.m.syms[s.idx()];
        let Def::Data(d) = &sym.def else { return None };
        if d.writable || d.tls || sym.linkage == Linkage::Weak {
            return None;
        }
        let (from, to) = (usize::try_from(at).ok()?, usize::try_from(at + size as i64).ok()?);
        let bytes = d.bytes.get(from..to)?;
        if d.relocs.iter().any(|r| (r.at as usize) < to && from < r.at as usize + 8) {
            return None;
        }
        if size > 8 {
            return Some(bytes.iter().any(|&b| b != 0) as u64);
        }
        let mut k = [0; 8];
        k[..bytes.len()].copy_from_slice(bytes);
        Some(u64::from_le_bytes(k))
    }

    fn emit_effect(&mut self, op: Op) -> Value {
        let v = Value(self.f.insts.len() as u32);
        self.f.insts.push(Inst { op, ty: None });
        self.out.push(v);
        v
    }
    /// `x`, of 1, 2 or 4 bytes, over and over in a larger type.
    fn splat(&mut self, x: Value, ty: Ty) -> Value {
        let from = self.f.ty(x);
        let ones = match from {
            Ty::I8 => 0x0101_0101_0101_0101u64,
            Ty::I16 => 0x0001_0001_0001_0001,
            _ => 0x0000_0001_0000_0001,
        };
        if from == ty {
            return x;
        }
        if let Some(k) = self.c(x) {
            let k = (k & mask(from)).wrapping_mul(ones);
            if ty != Ty::V128 || k == 0 {
                return self.konst(ty, k & mask(ty));
            }
            let k = self.konst(Ty::I32, k & mask(Ty::I32));
            return self.spread(k);
        }
        let wide = if ty == Ty::V128 { Ty::I32 } else { ty };
        let mut y = if from == wide { x } else { self.emit(Op::Conv(Conv::ZExt, x), wide) };
        if from != wide {
            let k = self.konst(wide, ones & mask(wide));
            y = self.emit(Op::Bin(Bin::Mul, y, k), wide);
        }
        if ty == Ty::V128 { self.spread(y) } else { y }
    }
    fn spread(&mut self, x: Value) -> Value {
        let low = self.emit(Op::Vec { code: VecOp::MOVD, a: x, b: None }, Ty::V128);
        self.emit(Op::Vec { code: VecOp::new(0x66, 1, 0x70).imm(0), a: low, b: None }, Ty::V128)
    }
    /// The value of 1, 2 or 4 bytes that was stored in each such part of 16 bytes.
    fn equal_pieces(&self, base: Value, at: i64) -> Option<Value> {
        let first = self.memory.iter().rev().find(|k| k.base == base && k.at == at && k.size <= 4)?;
        let (n, x) = (first.size, first.val);
        if self.f.ty(x).is_float() {
            return None;
        }
        (1..16 / n as i64).all(|i| self.memory.iter().any(|k| k.base == base && k.at == at + i * n as i64 && k.size == n && k.val == x)).then_some(x)
    }

    /// Handles an instruction that is not pure; tells whether it is gone.
    fn memory(&mut self, v: Value) -> bool {
        match *self.op(v) {
            Op::Load(p) => {
                let ty = self.f.ty(v);
                let (base, at) = self.place(p);
                let size = ty.size();
                if let Some(k) = self.constant_data(base, at, size) {
                    if !ty.is_wide() {
                        let x = self.konst(ty, k);
                        self.subst.set(v, x);
                        return true;
                    } else if k == 0 {
                        let x = self.konst(ty, 0);
                        self.subst.set(v, x);
                        return true;
                    }
                }
                let known = self.memory.iter().rev().find(|k| k.base == base && k.at == at && k.size == size);
                if let Some(val) = known.map(|k| k.val)
                    && (self.f.ty(val) == ty || !ty.is_wide() && !self.f.ty(val).is_wide())
                {
                    let x = if self.f.ty(val) == ty { val } else { self.emit(Op::Conv(Conv::Bitcast, val), ty) };
                    self.subst.set(v, x);
                    return true;
                }
                if size == 16
                    && let Some(x) = self.equal_pieces(base, at)
                {
                    let x = self.splat(x, ty);
                    self.subst.set(v, x);
                    return true;
                }
                self.reads((base, at), Some(size as u64));
                self.learn(Known { base, at, size, val: v, store: None });
            }
            Op::Store { ptr, val } => {
                if *self.op(val) == Op::Undef {
                    return true;
                }
                let (base, at) = self.place(ptr);
                let size = self.f.ty(val).size();
                if let Some(k) = self.memory.iter().rev().find(|k| k.base == base && k.at == at && k.size == size) {
                    if k.val == val {
                        return true;
                    }
                    if let Some(s) = k.store {
                        // Overwritten before anything could read it.
                        self.f.insts[s.idx()] = Inst { op: Op::Undef, ty: Some(Ty::I8) };
                    }
                }
                self.writes((base, at), Some(size as u64));
                self.learn(Known { base, at, size, val, store: Some(v) });
            }
            Op::MemCopy { dst, src, len } | Op::MemMove { dst, src, len } => {
                let n = self.c(len);
                if n == Some(0) || dst == src {
                    return true;
                }
                let (from, to) = (self.place(src), self.place(dst));
                // One value, like `ptr::copy(a, b, 1)` in every loop that sorts. The code for panics
                // needs its locals in memory, so nothing is loaded from those.
                if let (Op::MemMove { .. }, Some(ty)) = (self.op(v), n.and_then(int_of))
                    && !matches!(self.op(from.0), Op::Alloca { .. })
                {
                    self.reads(from, n);
                    let val = self.emit(Op::Load(src), ty);
                    self.learn(Known { base: from.0, at: from.1, size: ty.size(), val, store: None });
                    self.f.insts[v.idx()].op = Op::Store { ptr: dst, val };
                    return self.memory(v);
                }
                self.reads(from, n);
                self.writes(to, n);
            }
            Op::MemSet { dst, byte, len } => {
                let n = self.c(len);
                if n == Some(0) {
                    return true;
                }
                // A few stores: a call costs more, and what is loaded next waits for its bytes.
                if let Some(n) = n.filter(|&n| n <= 64 && (n & 15).count_ones() + (n >> 4) as u32 <= 4) {
                    let mut at = 0;
                    while at < n {
                        let ty = [Ty::V128, Ty::I64, Ty::I32, Ty::I16, Ty::I8].into_iter().find(|t| t.size() as u64 <= n - at).unwrap();
                        let val = self.splat(byte, ty);
                        let ptr = if at == 0 {
                            dst
                        } else {
                            let k = self.konst(Ty::I64, at);
                            self.emit(Op::Bin(Bin::Add, dst, k), Ty::I64)
                        };
                        at += ty.size() as u64;
                        if at == n {
                            self.f.insts[v.idx()].op = Op::Store { ptr, val };
                            return self.memory(v);
                        }
                        let w = self.emit_effect(Op::Store { ptr, val });
                        if self.memory(w) {
                            self.f.insts[w.idx()].op = Op::Undef;
                            self.f.insts[w.idx()].ty = Some(Ty::I8);
                        }
                    }
                }
                self.writes(self.place(dst), n);
            }
            Op::Call { .. } | Op::Raw { .. } | Op::Fence | Op::AtomicLoad(_) | Op::AtomicStore { .. } | Op::AtomicRmw { .. } | Op::CmpXchg { .. } => {
                let mut memory = std::mem::take(&mut self.memory);
                let args = if let Op::Call { args, .. } = self.op(v) { &args[..] } else { &[] };
                memory.retain(|k| !sees(self.f, &self.kinds, &self.root, args, k.base));
                // The code for panics may read what was stored before.
                if !matches!(*self.op(v), Op::Call { pad: 0, .. }) {
                    memory.iter_mut().for_each(|k| k.store = None);
                }
                self.memory = memory;
            }
            Op::NonZero(p) => {
                if matches!(self.op(p), Op::SymAddr(_) | Op::Const(_)) || self.in_local(p) || self.nonzero.contains(&p) {
                    return true;
                }
                self.nonzero.push(p);
            }
            Op::Trap => self.memory.iter_mut().for_each(|k| k.store = None),
            // What a block leaves in memory may be read by any block after it.
            ref op if op.is_terminator() => self.memory.iter_mut().for_each(|k| k.store = None),
            _ => {}
        }
        false
    }

    // Folding.

    /// A value equal to `v`, if there is a simpler one. May also rewrite `v` in place.
    fn fold(&mut self, v: Value, ty: Option<Ty>) -> Option<Value> {
        match *self.op(v) {
            Op::Bin(op, a, b) => self.fold_bin(v, op, a, b),
            Op::Un(op, a) => self.fold_un(op, a),
            Op::Cmp(op, a, b) => self.fold_cmp(v, op, a, b),
            Op::Conv(op, a) => self.fold_conv(v, op, a, ty.unwrap()),
            Op::Ovf(op, a, b) => {
                let t = self.f.ty(a);
                if let (Some(x), Some(y)) = (self.c(a), self.c(b)) {
                    let (n, sx, sy) = (t.bits(), signed(t, x) as i128, signed(t, y) as i128);
                    let (x, y) = (x as i128, y as i128);
                    let fits = |r: i128| r >= -(1 << (n - 1)) && r < 1 << (n - 1);
                    let over = match op {
                        Ovf::SAdd => !fits(sx + sy),
                        Ovf::SSub => !fits(sx - sy),
                        Ovf::SMul => !fits(sx * sy),
                        Ovf::UAdd => (x + y) >> n != 0,
                        Ovf::USub => x < y,
                        Ovf::UMul => (x as u128 * y as u128) >> n != 0,
                    };
                    return Some(self.bool(over));
                }
                match (op, self.c(b)) {
                    (Ovf::SMul | Ovf::UMul, Some(0 | 1)) if t != Ty::I8 || op == Ovf::UMul => Some(self.bool(false)),
                    (Ovf::SAdd | Ovf::UAdd | Ovf::SSub | Ovf::USub, Some(0)) => Some(self.bool(false)),
                    (Ovf::USub, _) => Some(self.emit(Op::Cmp(Cmp::Ult, a, b), Ty::I8)),
                    (Ovf::UAdd, Some(k)) => {
                        let k = self.konst(t, k.wrapping_neg());
                        Some(self.emit(Op::Cmp(Cmp::Uge, a, k), Ty::I8))
                    }
                    _ => None,
                }
            }
            Op::Select { cond, t, f } => {
                if t == f {
                    return Some(t);
                }
                if let Some(k) = self.c(cond) {
                    return Some(if k != 0 { t } else { f });
                }
                let (cond, not) = self.condition(cond);
                let (t, f) = if not { (f, t) } else { (t, f) };
                if ty == Some(Ty::I8) && self.is_bool(cond, 2) {
                    match (self.c(t), self.c(f)) {
                        (Some(1), Some(0)) => return Some(cond),
                        (Some(0), Some(1)) => return Some(self.not(cond)),
                        _ => {}
                    }
                }
                self.f.insts[v.idx()].op = Op::Select { cond, t, f };
                None
            }
            Op::CondBr { cond, t, f } => {
                let (cond, not) = self.condition(cond);
                let (t, f) = if not { (f, t) } else { (t, f) };
                self.f.insts[v.idx()].op = Op::CondBr { cond, t, f };
                None
            }
            Op::Call { callee: Callee::Ptr(p), .. } if let Op::SymAddr(s) = *self.op(p) => {
                let Op::Call { callee, .. } = &mut self.f.insts[v.idx()].op else { unreachable!() };
                *callee = Callee::Sym(s);
                None
            }
            // The top bits of `0 > x` are those of `x`.
            Op::Vec { code: VecOp::MOVMSK, a, b: None }
                if let Op::Vec { code: VecOp::PCMPGTB, a: zero, b: Some(x) } = *self.op(a)
                    && *self.op(zero) == Op::Const(0) =>
            {
                Some(self.emit(Op::Vec { code: VecOp::MOVMSK, a: x, b: None }, Ty::I32))
            }
            Op::Vec { code, a, b } if self.f.ty(a) != Ty::V256 && self.f.ty(v) != Ty::V256 => self.vector(v, code, a, b),
            _ => None,
        }
    }
    /// The bytes of a vector or number that is made of constants.
    fn known_bytes(&self, v: Value, depth: u32) -> Option<[u8; 16]> {
        match *self.op(v) {
            Op::Const(k) => Some(((k & mask(self.f.ty(v))) as u128).to_le_bytes()),
            Op::Vec { code, a, b } if depth > 0 && self.f.ty(v) == Ty::V128 && self.f.ty(a) != Ty::V256 => {
                let a = self.known_bytes(a, depth - 1)?;
                let b = match b {
                    Some(b) => Some(self.known_bytes(b, depth - 1)?),
                    None => None,
                };
                vec::evaluate(code, a, b)
            }
            _ => None,
        }
    }
    /// A number of bytes, up to 16, that a vector is a repetition of.
    fn period(&self, v: Value) -> u32 {
        const SPREAD: VecOp = VecOp::new(0x66, 1, 0x70).imm(0);
        const UNPACK_64: VecOp = VecOp::new(0x66, 1, 0x6c);
        match *self.op(v) {
            Op::Const(0) => 1,
            Op::Vec { code: UNPACK_64, a, b } if b == Some(a) => 8,
            Op::Vec { code: SPREAD, a, b: None } => {
                if let Op::Vec { code: VecOp::MOVD, a: x, b: None } = *self.op(a)
                    && let Op::Bin(Bin::Mul, x, k) = *self.op(x)
                    && let (Op::Conv(Conv::ZExt, x), Some(k)) = (self.op(x), self.c(k))
                {
                    match (self.f.ty(*x), k) {
                        (Ty::I8, 0x0101_0101) => return 1,
                        (Ty::I16, 0x0001_0001) => return 2,
                        _ => {}
                    }
                }
                4
            }
            _ => 16,
        }
    }
    /// Vectors of 16 bytes: what is known, and what changes nothing.
    fn vector(&mut self, v: Value, code: VecOp, a: Value, b: Option<Value>) -> Option<Value> {
        let ty = self.f.ty(v);
        if code.map != 1 || code == VecOp::MOVD {
            return None;
        }
        let o = |o: u8| VecOp::new(0x66, 1, o);
        const DOWN: VecOp = VecOp { ext: Some(2), ..VecOp::new(0x66, 1, 0x72).imm(16) };
        const UP: VecOp = VecOp { ext: Some(6), ..DOWN };
        if let Some(x) = self.known_bytes(v, 6).map(u128::from_le_bytes)
            && (x == 0 || ty != Ty::V128)
        {
            return Some(self.konst(ty, x as u64));
        }
        if code == VecOp::MOVMSK
            && let Op::Vec { code, a, b: Some(b) } = *self.op(a)
            && a == b
            && code.prefix == 0x66
            && matches!(code.op, 0x74..=0x76)
        {
            return Some(self.konst(ty, 0xffff));
        }
        if let (0x70, Some(k), None) = (code.op, code.imm, b) {
            // Picks parts that are the same everywhere.
            let same = match code.prefix {
                0x66 => k == 0xe4 || self.period(a) <= if matches!(k, 0x44 | 0x4e | 0xee) { 8 } else { 4 },
                _ => k == 0xe4 || self.period(a) <= 2,
            };
            return same.then_some(a);
        }
        let b = b?;
        if code.prefix != 0x66 {
            return None;
        }
        if let 0xd1..=0xd3 | 0xe1 | 0xe2 | 0xf1..=0xf3 = code.op {
            // A known distance goes into the instruction.
            let by = u64::from_le_bytes(self.known_bytes(b, 6)?[..8].try_into().unwrap());
            let (bits, ext) = (8 << (code.op & 15), [2, 4, 6][(code.op >> 4) as usize - 0xd]);
            return Some(match by {
                0 => a,
                _ if by >= bits && ext != 4 => self.konst(ty, 0),
                _ => self.emit(Op::Vec { code: VecOp { ext: Some(ext), ..o(0x70 | code.op & 15).imm(by.min(bits - 1) as u8) }, a, b: None }, ty),
            });
        }
        let zero = |x: Value| *self.op(x) == Op::Const(0);
        match code.op {
            0xdb | 0xeb if a == b => Some(a),
            0xdb if zero(a) || zero(b) => Some(self.konst(ty, 0)),
            0xef | 0xdf if a == b => Some(self.konst(ty, 0)),
            0xdf if zero(b) => Some(b),
            0xeb | 0xef | 0xdf | 0xfc..=0xfe | 0xd4 if zero(a) => Some(b),
            0xeb | 0xef | 0xfc..=0xfe | 0xd4 | 0xf8..=0xfb if zero(b) => Some(a),
            // Turns the bits round twice, or picks by such bits.
            0xef if let Op::Vec { code: c, a: x, b: Some(y) } = *self.op(a)
                && c == code
                && y == b =>
            {
                Some(x)
            }
            // Turned by half of each 4 bytes.
            0xeb if let Op::Vec { code: c, a: x, b: None } = *self.op(a)
                && let Op::Vec { code: d, a: y, b: None } = *self.op(b)
                && x == y
                && ((c, d) == (DOWN, UP) || (c, d) == (UP, DOWN)) =>
            {
                let low = self.emit(Op::Vec { code: VecOp::new(0xf2, 1, 0x70).imm(0xb1), a: x, b: None }, ty);
                Some(self.emit(Op::Vec { code: VecOp::new(0xf3, 1, 0x70).imm(0xb1), a: low, b: None }, ty))
            }
            0xdb | 0xdf => {
                let (x, y) = if code.op == 0xdb && self.turned(b).is_some() { (b, a) } else { (a, b) };
                let x = self.turned(x)?;
                Some(self.emit(Op::Vec { code: o(code.op ^ 0xdb ^ 0xdf), a: x, b: Some(y) }, ty))
            }
            // The greater or smaller of two is picked by comparing.
            0xeb => {
                let Op::Vec { code: c, a: m, b: Some(x) } = *self.op(a) else { return None };
                let Op::Vec { code: d, a: n, b: Some(y) } = *self.op(b) else { return None };
                let Op::Vec { code: e, a: p, b: Some(q) } = *self.op(m) else { return None };
                if m != n || c != o(0xdb) || d != o(0xdf) {
                    return None;
                }
                let (p, q, max, min) = match e {
                    _ if e == o(0x65) => (p, q, 0xee, 0xea),
                    _ if e == VecOp::PCMPGTB => (self.flipped(p)?, self.flipped(q)?, 0xde, 0xda),
                    _ => return None,
                };
                let op = if (p, q) == (x, y) {
                    max
                } else if (q, p) == (x, y) {
                    min
                } else {
                    return None;
                };
                Some(self.emit(Op::Vec { code: o(op), a: x, b: Some(y) }, ty))
            }
            _ => None,
        }
    }
    /// What a vector is all the other bits of.
    fn turned(&self, v: Value) -> Option<Value> {
        self.exclusive(v, u64::MAX)
    }
    /// What a vector is with the top bit of each byte changed.
    fn flipped(&self, v: Value) -> Option<Value> {
        self.exclusive(v, 0x8080_8080_8080_8080)
    }
    fn exclusive(&self, v: Value, with: u64) -> Option<Value> {
        let Op::Vec { code, a, b: Some(b) } = *self.op(v) else { return None };
        (code == VecOp::new(0x66, 1, 0xef) && self.known_bytes(b, 3)? == ((with as u128) << 64 | with as u128).to_le_bytes()).then_some(a)
    }
    /// Looks through negations; tells whether an odd number of them was removed.
    fn condition(&mut self, mut c: Value) -> (Value, bool) {
        let mut not = false;
        while let Op::Cmp(op @ (Cmp::Eq | Cmp::Ne), a, b) = *self.op(c)
            && self.c(b) == Some(0)
            && self.f.ty(a) == Ty::I8
        {
            not ^= op == Cmp::Eq;
            c = a;
        }
        (c, not)
    }
    fn not(&mut self, c: Value) -> Value {
        let zero = self.konst(Ty::I8, 0);
        self.emit(Op::Cmp(Cmp::Eq, c, zero), Ty::I8)
    }

    fn fold_bin(&mut self, v: Value, op: Bin, mut a: Value, mut b: Value) -> Option<Value> {
        let ty = self.f.ty(a);
        if commutes(op) && (self.c(a).is_some() && self.c(b).is_none() || self.c(b).is_none() && a > b) {
            std::mem::swap(&mut a, &mut b);
            self.f.insts[v.idx()].op = Op::Bin(op, a, b);
        }
        if ty.is_float() {
            return None;
        }
        if let (Some(x), Some(y)) = (self.c(a), self.c(b)) {
            return bin_eval(op, ty, x, y).map(|k| self.konst(ty, k));
        }
        if op == Bin::And
            && let (&Op::Cmp(p, x, lo), &Op::Cmp(q, y, hi)) = (self.op(a), self.op(b))
            && let (Some(k), Some(n)) = (self.c(lo), self.c(hi))
            && x == y
            && let t = self.f.ty(x)
            && !t.is_wide()
            && let (Some(p), Some(q)) = (range(p, t, k), range(q, t, n))
            && (p.0 == 0 || q.0 == 0)
            && let (lo, hi) = (p.0.max(q.0), p.1.min(q.1))
            && lo <= hi
        {
            let (from, size) = (self.konst(t, lo), self.konst(t, hi - lo));
            let d = if lo == 0 { x } else { self.emit(Op::Bin(Bin::Sub, x, from), t) };
            return Some(self.emit(Op::Cmp(Cmp::Ule, d, size), Ty::I8));
        }
        if a == b {
            match op {
                Bin::Sub | Bin::Xor => return Some(self.konst(ty, 0)),
                Bin::And | Bin::Or => return Some(a),
                _ => {}
            }
        }
        if op == Bin::Sub && self.c(a) == Some(0) {
            return Some(self.emit(Op::Un(Un::Neg, b), ty));
        }
        // What is left of `n` after `n - 8`.
        match (op, self.op(a), self.op(b)) {
            (Bin::Sub, _, &Op::Bin(Bin::Add, x, y)) if x == a && self.c(y).is_some() => {
                let k = self.c(y).unwrap();
                return Some(self.konst(ty, k.wrapping_neg()));
            }
            (Bin::Sub, &Op::Bin(Bin::Add, x, y), _) if x == b => return Some(y),
            (Bin::Sub, &Op::Bin(Bin::Add, x, y), _) if y == b => return Some(x),
            (Bin::Sub, _, &Op::Bin(Bin::Sub, x, y)) if x == a => return Some(y),
            (Bin::Add, &Op::Bin(Bin::Sub, x, y), _) if y == b => return Some(x),
            (Bin::Add, _, &Op::Bin(Bin::Sub, x, y)) if y == a => return Some(x),
            _ => {}
        }
        let k = self.c(b)?;
        let all = mask(ty);
        match (op, k) {
            (Bin::Add | Bin::Sub | Bin::Or | Bin::Xor | Bin::Shl | Bin::Shr | Bin::Sar | Bin::Rotl | Bin::Rotr, 0) => return Some(a),
            (Bin::Mul | Bin::UDiv | Bin::SDiv, 1) => return Some(a),
            (Bin::Mul | Bin::And | Bin::UMulHi, 0) | (Bin::URem | Bin::SRem, 1) => return Some(self.konst(ty, 0)),
            (Bin::And, k) if k == all => return Some(a),
            (Bin::Or, k) if k == all => return Some(b),
            (Bin::Xor, k) if k == all => return Some(self.emit(Op::Un(Un::Not, a), ty)),
            (Bin::Xor, 1) if ty == Ty::I8 && self.is_bool(a, 2) => return Some(self.not(a)),
            (Bin::Sub, k) => {
                let k = self.konst(ty, k.wrapping_neg());
                return Some(self.emit(Op::Bin(Bin::Add, a, k), ty));
            }
            (Bin::Mul | Bin::UDiv, k) if k.is_power_of_two() => {
                let n = self.konst(ty, k.trailing_zeros() as u64);
                return Some(self.emit(Op::Bin(if op == Bin::Mul { Bin::Shl } else { Bin::Shr }, a, n), ty));
            }
            // Rounds towards 0: a negative number gets k - 1 added first.
            (Bin::SDiv | Bin::SRem, k) if k.is_power_of_two() && matches!(ty, Ty::I32 | Ty::I64) && k < 1 << 31 => {
                let (n, bits) = (k.trailing_zeros() as u64, ty.bits() as u64);
                let (top, down, by) = (self.konst(ty, bits - 1), self.konst(ty, bits - n), self.konst(ty, n));
                let sign = self.emit(Op::Bin(Bin::Sar, a, top), ty);
                let more = self.emit(Op::Bin(Bin::Shr, sign, down), ty);
                let sum = self.emit(Op::Bin(Bin::Add, a, more), ty);
                if op == Bin::SDiv {
                    return Some(self.emit(Op::Bin(Bin::Sar, sum, by), ty));
                }
                let m = self.konst(ty, k.wrapping_neg() & all);
                let low = self.emit(Op::Bin(Bin::And, sum, m), ty);
                return Some(self.emit(Op::Bin(Bin::Sub, a, low), ty));
            }
            (Bin::URem, k) if k.is_power_of_two() => {
                let m = self.konst(ty, k - 1);
                return Some(self.emit(Op::Bin(Bin::And, a, m), ty));
            }
            (Bin::UDiv, k) if ty == Ty::I32 || ty == Ty::I64 => return self.divide(a, k, ty),
            (Bin::URem, k) if ty == Ty::I32 || ty == Ty::I64 => {
                let q = self.divide(a, k, ty)?;
                let p = self.emit(Op::Bin(Bin::Mul, q, b), ty);
                return Some(self.emit(Op::Bin(Bin::Sub, a, p), ty));
            }
            _ => {}
        }
        // (x op k1) op k2
        if let Op::Bin(inner, x, y) = *self.op(a)
            && inner == op
            && let Some(j) = self.c(y)
        {
            let k = match op {
                Bin::Add => j.wrapping_add(k),
                Bin::Mul => j.wrapping_mul(k),
                Bin::And => j & k,
                Bin::Or => j | k,
                Bin::Xor => j ^ k,
                Bin::Shl | Bin::Shr if j + k < ty.bits() as u64 => j + k,
                _ => return None,
            };
            let k = self.konst(ty, k);
            return Some(self.emit(Op::Bin(op, x, k), ty));
        }
        None
    }

    /// Unsigned division by a constant that is not a power of two, as a multiplication
    /// (Granlund and Montgomery).
    fn divide(&mut self, a: Value, k: u64, ty: Ty) -> Option<Value> {
        // Code that is never reached can have this.
        if k == 0 {
            return None;
        }
        let n = ty.bits();
        let s = 64 - (k - 1).leading_zeros(); // 2^(s-1) < k < 2^s
        // The multiplier 2^(n+s)/k, rounded up, has n+1 bits; `m` is all but the top one.
        let m = (((1u128 << s) - k as u128) << n).div_ceil(k as u128) as u64;
        let (shift, one) = (self.konst(ty, s as u64 - 1), self.konst(ty, 1));
        let high = if n == 64 {
            let m = self.konst(Ty::I64, m);
            self.emit(Op::Bin(Bin::UMulHi, a, m), Ty::I64)
        } else {
            let wide = self.emit(Op::Conv(Conv::ZExt, a), Ty::I64);
            let (m, by) = (self.konst(Ty::I64, m), self.konst(Ty::I64, 32));
            let p = self.emit(Op::Bin(Bin::Mul, wide, m), Ty::I64);
            let p = self.emit(Op::Bin(Bin::Shr, p, by), Ty::I64);
            self.emit(Op::Conv(Conv::Trunc, p), Ty::I32)
        };
        let rest = self.emit(Op::Bin(Bin::Sub, a, high), ty);
        let half = self.emit(Op::Bin(Bin::Shr, rest, one), ty);
        let sum = self.emit(Op::Bin(Bin::Add, half, high), ty);
        Some(self.emit(Op::Bin(Bin::Shr, sum, shift), ty))
    }

    fn fold_un(&mut self, op: Un, a: Value) -> Option<Value> {
        let ty = self.f.ty(a);
        if let Op::Un(inner, x) = *self.op(a)
            && inner == op
            && matches!(op, Un::Neg | Un::Not | Un::Bswap | Un::FNeg)
        {
            return Some(x);
        }
        let k = self.c(a)?;
        let n = ty.bits();
        let r = match op {
            Un::Neg => k.wrapping_neg(),
            Un::Not => !k,
            Un::Bswap => k.swap_bytes() >> (64 - n),
            Un::Clz => (k.leading_zeros() - (64 - n)) as u64,
            Un::Ctz => k.trailing_zeros().min(n) as u64,
            Un::Popcnt => k.count_ones() as u64,
            Un::FNeg => k ^ 1 << (n - 1),
            Un::FAbs => k & !(1 << (n - 1)),
            Un::FSqrt => return None,
        };
        Some(self.konst(ty, r))
    }

    fn fold_cmp(&mut self, v: Value, op: Cmp, a: Value, b: Value) -> Option<Value> {
        let ty = self.f.ty(a);
        let (op, a, b) = self.order_cmp(op, a, b);
        self.f.insts[v.idx()].op = Op::Cmp(op, a, b);
        if let (Some(x), Some(y)) = (self.c(a), self.c(b)) {
            let r = cmp_eval(op, ty, x, y);
            return Some(self.bool(r));
        }
        if a == b && !op.is_float() {
            let r = matches!(op, Cmp::Eq | Cmp::Sle | Cmp::Sge | Cmp::Ule | Cmp::Uge);
            return Some(self.bool(r));
        }
        // `x - 8 <= x` tells whether there were 8: only then it does not wrap.
        let more = |a: Value, x: Value| match *self.op(a) {
            Op::Bin(Bin::Add, y, k) if y == x => self.c(k).map(|k| k.wrapping_neg() & mask(ty)).filter(|&k| k != 0),
            _ => None,
        };
        let turned = match op {
            Cmp::Eq | Cmp::Ne if more(a, b).or(more(b, a)).is_some() => return Some(self.bool(op == Cmp::Ne)),
            Cmp::Ult | Cmp::Ule => more(a, b).map(|k| (Cmp::Uge, b, k)).or_else(|| more(b, a).map(|k| (Cmp::Ult, a, k))),
            _ => None,
        };
        if let Some((op, x, k)) = turned {
            let k = self.konst(ty, k);
            return Some(self.emit(Op::Cmp(op, x, k), Ty::I8));
        }
        let k = self.c(b)?;
        if k == 0 && matches!(op, Cmp::Eq | Cmp::Ne) && (self.nonzero.contains(&a) || self.in_local(a)) {
            return Some(self.bool(op == Cmp::Ne));
        }
        match (op, k) {
            (Cmp::Ult, 0) => return Some(self.bool(false)),
            (Cmp::Uge, 0) => return Some(self.bool(true)),
            (Cmp::Ugt, 0) => return Some(self.emit(Op::Cmp(Cmp::Ne, a, b), Ty::I8)),
            (Cmp::Ule, 0) => return Some(self.emit(Op::Cmp(Cmp::Eq, a, b), Ty::I8)),
            (Cmp::Ult, 1) => {
                let zero = self.konst(ty, 0);
                return Some(self.emit(Op::Cmp(Cmp::Eq, a, zero), Ty::I8));
            }
            (Cmp::Ugt, k) if k == mask(ty) => return Some(self.bool(false)),
            (Cmp::Ule, k) if k == mask(ty) => return Some(self.bool(true)),
            _ => {}
        }
        let (lo, hi) = if self.facts.is_empty() || op.is_float() { (0, mask(ty)) } else { self.bounds(a, 2) };
        if let Some((from, to)) = range(op, ty, k) {
            if from <= lo && hi <= to {
                return Some(self.bool(true));
            }
            if hi < from || to < lo {
                return Some(self.bool(false));
            }
        } else if matches!(op, Cmp::Eq | Cmp::Ne) && (k < lo || hi < k) {
            return Some(self.bool(op == Cmp::Ne));
        }
        if ty == Ty::I8 && self.is_bool(a, 2) && matches!(op, Cmp::Eq | Cmp::Ne) {
            if k > 1 {
                return Some(self.bool(op == Cmp::Ne));
            }
            if (op == Cmp::Ne) == (k == 0) {
                return Some(a);
            }
            // The negation of a comparison is another comparison.
            if let Op::Cmp(inner, x, y) = *self.op(a)
                && let Some(not) = cmp_not(inner)
            {
                return Some(self.emit(Op::Cmp(not, x, y), Ty::I8));
            }
            if k == 1 {
                let zero = self.konst(ty, 0);
                return Some(self.emit(Op::Cmp(Cmp::Eq, a, zero), Ty::I8));
            }
            return None;
        }
        // Compare before widening.
        if let Op::Conv(Conv::ZExt, x) = *self.op(a) {
            let narrow = self.f.ty(x);
            let unsigned = matches!(op, Cmp::Eq | Cmp::Ne | Cmp::Ult | Cmp::Ule | Cmp::Ugt | Cmp::Uge);
            if k <= mask(narrow) && unsigned {
                let k = self.konst(narrow, k);
                return Some(self.emit(Op::Cmp(op, x, k), Ty::I8));
            }
            if k > mask(narrow) && matches!(op, Cmp::Eq | Cmp::Ne) {
                return Some(self.bool(op == Cmp::Ne));
            }
        }
        // x + j == k, but not for a counter: with only its next value there, one register does for both.
        if let (Op::Bin(Bin::Add, x, y), Cmp::Eq | Cmp::Ne) = (self.op(a).clone(), op)
            && !matches!(self.op(x), Op::Phi(inputs) if inputs.iter().any(|i| i.1 == a))
            && let Some(j) = self.c(y)
        {
            let k = self.konst(ty, k.wrapping_sub(j));
            return Some(self.emit(Op::Cmp(op, x, k), Ty::I8));
        }
        None
    }

    /// The smallest and the largest number, without a sign, that the tests on the way here leave.
    fn bounds(&self, v: Value, depth: u32) -> (u64, u64) {
        let ty = self.f.ty(v);
        let top = mask(ty);
        let (mut lo, mut hi) = match *self.op(v) {
            Op::Const(k) => (k & top, k & top),
            Op::Bin(Bin::And, _, k) if let Some(k) = self.c(k) => (0, k & top),
            Op::Bin(Bin::Add, x, k)
                if depth > 0
                    && let Some(k) = self.c(k) =>
            {
                let (lo, hi) = self.bounds(x, depth - 1);
                let (from, to) = (lo.wrapping_add(k) & top, hi.wrapping_add(k) & top);
                // Unless some of them wrap and others do not.
                if from <= to { (from, to) } else { (0, top) }
            }
            Op::Select { t, f, .. } if depth > 0 => {
                let (a, b) = (self.bounds(t, depth - 1), self.bounds(f, depth - 1));
                (a.0.min(b.0), a.1.max(b.1))
            }
            _ => (0, top),
        };
        for &(c, holds) in self.facts.iter().rev().take(16) {
            if let Op::Cmp(op, x, k) = *self.op(c)
                && x == v
                && let (Some(k), Some(holds)) = (self.c(k), self.c(holds))
                && let Some(op) = if holds != 0 { Some(op) } else { cmp_not(op) }
                && let Some((from, to)) = range(op, ty, k)
                && from <= hi
                && lo <= to
            {
                (lo, hi) = (lo.max(from), hi.min(to));
            }
        }
        (lo, hi)
    }

    fn fold_conv(&mut self, v: Value, op: Conv, a: Value, to: Ty) -> Option<Value> {
        let from = self.f.ty(a);
        if from == to {
            return Some(a);
        }
        if *self.op(a) == Op::Undef && op == Conv::Bitcast {
            self.f.insts[v.idx()].op = Op::Undef;
            return None;
        }
        if let Some(k) = self.c(a) {
            let r = match op {
                Conv::ZExt | Conv::Trunc | Conv::Bitcast => k,
                Conv::SExt => signed(from, k) as u64,
                _ => return None,
            };
            return Some(self.konst(to, r));
        }
        let Op::Conv(inner, x) = *self.op(a) else { return None };
        let source = self.f.ty(x);
        let conv = match (inner, op) {
            (Conv::Bitcast, Conv::Bitcast) => Conv::Bitcast,
            (Conv::ZExt, Conv::ZExt | Conv::SExt) => Conv::ZExt,
            (Conv::SExt, Conv::SExt) => Conv::SExt,
            (Conv::Trunc, Conv::Trunc) => Conv::Trunc,
            (Conv::ZExt | Conv::SExt, Conv::Trunc) => match source.size().cmp(&to.size()) {
                std::cmp::Ordering::Less => inner,
                std::cmp::Ordering::Equal => return Some(x),
                std::cmp::Ordering::Greater => Conv::Trunc,
            },
            (Conv::Trunc, Conv::ZExt) if source == to => {
                let m = self.konst(to, mask(from));
                return Some(self.emit(Op::Bin(Bin::And, x, m), to));
            }
            _ => return None,
        };
        Some(self.emit(Op::Conv(conv, x), to))
    }
}

/// The type for a value of so many bytes.
fn int_of(bytes: u64) -> Option<Ty> {
    Some(match bytes {
        1 => Ty::I8,
        2 => Ty::I16,
        4 => Ty::I32,
        8 => Ty::I64,
        16 => Ty::V128,
        _ => return None,
    })
}

/// The numbers for which `x op k` holds, if they are one range.
fn range(op: Cmp, ty: Ty, k: u64) -> Option<(u64, u64)> {
    let (k, top) = (k & mask(ty), mask(ty));
    Some(match op {
        Cmp::Ult => (0, k.checked_sub(1)?),
        Cmp::Ule => (0, k),
        Cmp::Ugt => (k.checked_add(1).filter(|&k| k <= top)?, top),
        Cmp::Uge => (k, top),
        _ => return None,
    })
}
