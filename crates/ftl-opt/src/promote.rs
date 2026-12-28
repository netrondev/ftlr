//! Splits local variables into their fields and turns those into SSA values: FTLC's
//! `ir/mem2reg.cpp` and `ir/promote.cpp` in one pass.

use crate::cfg::{Graph, NONE};
use crate::util::{Map, Subst};
use ftl_ir::*;

const MAX_SIZE: u64 = 1 << 12;
/// Pieces that one copy or local may be split into.
const MAX_FIELDS: usize = 24;

struct Local {
    size: u64,
    /// Offset and size of each field, sorted.
    fields: Vec<(u32, u32)>,
    ty: Vec<Ty>,
    /// Index of the first field among all fields.
    first: u32,
    /// Aligned like a vector, or the packed copy of one that an unaligned load makes.
    vector: bool,
    ok: bool,
}

struct Copy {
    dst: Value,
    src: Value,
    len: u32,
}

fn fields_in(fields: &[(u32, u32)], at: u32, len: u32) -> &[(u32, u32)] {
    let from = fields.partition_point(|x| x.0 < at);
    let to = fields.partition_point(|x| x.0 < at + len);
    &fields[from..to.max(from)]
}

fn int_of(size: u32) -> Ty {
    match size {
        1 => Ty::I8,
        2 => Ty::I16,
        4 => Ty::I32,
        8 => Ty::I64,
        16 => Ty::V128,
        _ => Ty::V256,
    }
}

impl Local {
    fn add(&mut self, at: u32, size: u32) -> bool {
        let k = self.fields.partition_point(|x| *x < (at, size));
        if self.fields.get(k) == Some(&(at, size)) {
            return false;
        }
        let apart = |x: Option<&(u32, u32)>| x.is_none_or(|x| x.0 + x.1 <= at || at + size <= x.0);
        if !apart(self.fields.get(k)) || (k > 0 && !apart(self.fields.get(k - 1))) || self.fields.len() == 4 * MAX_FIELDS {
            self.ok = false;
        }
        self.fields.insert(k, (at, size));
        true
    }
    /// Covers the bytes between the fields too, for a copy to memory that others read.
    fn fill(&mut self, at: u32, len: u32) -> bool {
        let mut gaps = vec![];
        let mut p = at;
        for &(f, s) in fields_in(&self.fields, at, len) {
            gaps.push((p, f));
            p = p.max(f + s);
        }
        gaps.push((p, at + len));
        let mut any = false;
        for (mut p, end) in gaps {
            // Probably a vector that is only passed on here. In pieces it could not be put into one
            // register after inlining, so it stays in memory until then.
            if self.vector && p.next_multiple_of(16) + 16 <= end {
                self.ok = false;
                return true;
            }
            while p < end {
                let size = [8, 4, 2, 1].into_iter().find(|&s| p % s == 0 && p + s <= end).unwrap();
                any |= self.add(p, size);
                p += size;
                if !self.ok {
                    return true;
                }
            }
        }
        any
    }
}

/// Where a pointer points: a local's index and an offset in it.
type Root = (u32, u32);

struct Promote<'a> {
    f: &'a mut Function,
    g: Graph,
    locals: Vec<Local>,
    root: Vec<Option<Root>>,
    /// The type and the value at the end of the current block of each field.
    ty: Vec<Ty>,
    cur: Vec<u32>,
    touched: Vec<u32>,
    ends: Map<(u32, u32), Value>,
    phis: Vec<(u32, u32, Value)>,
    out: Vec<Value>,
    subst: Subst,
}

pub fn promote(f: &mut Function) -> bool {
    promote_for(f, false)
}
/// With `inlines`, where the blocks for panics store them stays in memory.
pub fn promote_for(f: &mut Function, inlines: bool) -> bool {
    // Pointers into locals, and which locals are used in other ways than load, store and copy.
    let mut root: Vec<Option<Root>> = vec![None; f.insts.len()];
    let mut locals: Vec<Local> = vec![];
    for &v in &f.blocks[0] {
        if let Op::Alloca { size, align } = f.inst(v).op {
            root[v.idx()] = Some((locals.len() as u32, 0));
            let ok = size <= MAX_SIZE;
            locals.push(Local { size, fields: vec![], ty: vec![], first: 0, vector: align >= 16 || (align == 1 && matches!(size, 16 | 32)), ok });
        }
    }
    if !locals.iter().any(|l| l.ok) {
        return false;
    }
    let g = Graph::new(f);
    let mut copies: Vec<Copy> = vec![];
    // That an address in a local is not 0 needs no address.
    let mut idle: Vec<(Value, Op)> = vec![];
    for &b in &g.order {
        for &v in &f.blocks[b as usize] {
            let i = f.inst(v);
            let mut access = |p: Value, size: u64| {
                if let Some((l, at)) = root[p.idx()] {
                    let l = &mut locals[l as usize];
                    if at as u64 + size > l.size {
                        l.ok = false;
                    } else if l.ok {
                        l.add(at, size as u32);
                    }
                }
            };
            match &i.op {
                Op::Alloca { .. } => {}
                &Op::Bin(Bin::Add, p, k) if root[p.idx()].is_some() => {
                    let (l, at) = root[p.idx()].unwrap();
                    match f.inst(k).op {
                        Op::Const(k) if (at as u64).wrapping_add(k) <= locals[l as usize].size => {
                            root[v.idx()] = Some((l, at + k as u32));
                        }
                        _ => locals[l as usize].ok = false,
                    }
                    if let Some((l, _)) = root[k.idx()] {
                        locals[l as usize].ok = false;
                    }
                }
                &Op::NonZero(p) if root[p.idx()].is_some() => idle.push((v, Op::Undef)),
                Op::Gone(_) => {}
                &Op::Cmp(op @ (Cmp::Eq | Cmp::Ne), p, k) if root[p.idx()].is_some() && f.inst(k).op == Op::Const(0) => {
                    idle.push((v, Op::Const((op == Cmp::Ne) as u64)));
                }
                &Op::Load(p) => access(p, i.ty.unwrap().size() as u64),
                &Op::Store { ptr, val } => {
                    access(ptr, f.ty(val).size() as u64);
                    if inlines && let (Op::Caught, Some((l, _))) = (&f.inst(val).op, root[ptr.idx()]) {
                        locals[l as usize].ok = false;
                    }
                    if let Some((l, _)) = root[val.idx()] {
                        locals[l as usize].ok = false;
                    }
                }
                &Op::MemCopy { dst, src, len } if matches!(f.inst(len).op, Op::Const(..=MAX_SIZE)) => {
                    let Op::Const(len) = f.inst(len).op else { unreachable!() };
                    let mut any = false;
                    for p in [dst, src] {
                        if let Some((l, at)) = root[p.idx()] {
                            locals[l as usize].ok &= at as u64 + len <= locals[l as usize].size;
                            any = true;
                        }
                    }
                    if any {
                        copies.push(Copy { dst, src, len: len as u32 });
                    }
                }
                &Op::MemSet { dst, byte, len } if let (Op::Const(_), Op::Const(len)) = (&f.inst(byte).op, &f.inst(len).op) => {
                    if let Some((l, at)) = root[dst.idx()] {
                        locals[l as usize].ok &= (at as u64).checked_add(*len).is_some_and(|e| e <= locals[l as usize].size);
                    }
                }
                // It is not needed any more once the values are in registers.
                Op::Suspend { vals, .. } => vals.iter().for_each(|x| {
                    if let Some((l, _)) = root[x.idx()] {
                        locals[l as usize].ok = false;
                    }
                }),
                op => op.for_each_operand(|x| {
                    if let Some((l, _)) = root[x.idx()] {
                        locals[l as usize].ok = false;
                    }
                }),
            }
        }
    }
    // The phis at the start of a loop come before the addresses that they get from its end.
    for &b in &g.order {
        for &v in &f.blocks[b as usize] {
            let Op::Phi(inputs) = &f.inst(v).op else { break };
            for (l, _) in inputs.iter().filter_map(|i| root[i.1.idx()]) {
                locals[l as usize].ok = false;
            }
        }
    }
    for (v, op) in idle {
        f.insts[v.idx()] = Inst { op, ty: Some(Ty::I8) };
    }
    // Vectors cannot be made from a repeated byte other than 0.
    for &v in f.blocks.iter().flatten() {
        if let Op::MemSet { dst, byte, len } = f.inst(v).op
            && let Some((l, at)) = root[dst.idx()]
            && let (Op::Const(k), Op::Const(len)) = (&f.inst(byte).op, &f.inst(len).op)
            && k & 0xff != 0
            && fields_in(&locals[l as usize].fields, at, *len as u32).iter().any(|x| x.1 > 8)
        {
            locals[l as usize].ok = false;
        }
    }
    // Both sides of a copy between locals need the same fields.
    // Bytes that no load or store names are covered last, when the fields of vectors are known.
    let mut fill = false;
    let mut todo = !copies.is_empty();
    while todo || !std::mem::replace(&mut fill, true) {
        todo = false;
        for c in &copies {
            let side = |p: Value, locals: &[Local]| root[p.idx()].filter(|r| locals[r.0 as usize].ok);
            let (d, s) = (side(c.dst, &locals), side(c.src, &locals));
            if fill && let (Some((l, at)), None) = (s, d) {
                todo |= locals[l as usize].fill(at, c.len);
            }
            for (to, from) in [(d, s), (s, d)] {
                let (Some((to, to_at)), Some((from, from_at))) = (to, from) else { continue };
                if from as usize == to as usize {
                    // Copying within one local.
                    locals[to as usize].ok = false;
                    todo = true;
                    continue;
                }
                let fields = fields_in(&locals[from as usize].fields, from_at, c.len).to_vec();
                for (at, size) in fields {
                    if at + size > from_at + c.len {
                        locals[from as usize].ok = false;
                        todo = true;
                    } else {
                        todo |= locals[to as usize].add(at - from_at + to_at, size);
                    }
                }
            }
            // A field that a copy cuts in two, or too many of them.
            for r in [d, s].into_iter().flatten() {
                let l = &mut locals[r.0 as usize];
                let cut = |p: u32| l.fields.iter().any(|x| x.0 < p && p < x.0 + x.1);
                if l.ok && (cut(r.1) || cut(r.1 + c.len) || fields_in(&l.fields, r.1, c.len).len() > MAX_FIELDS) {
                    l.ok = false;
                    todo = true;
                }
            }
        }
    }
    let mut count = 0;
    for l in locals.iter_mut().filter(|l| l.ok) {
        l.first = count;
        count += l.fields.len() as u32;
        l.ty = l.fields.iter().map(|x| int_of(x.1)).collect();
    }
    if !locals.iter().any(|l| l.ok) {
        return false;
    }
    // A field that is loaded as a float is kept as one.
    for &v in f.blocks.iter().flatten() {
        if let Op::Load(p) = f.inst(v).op
            && f.ty(v).is_float()
            && let Some((l, at)) = root[p.idx()]
            && let l = &mut locals[l as usize]
            && l.ok
        {
            let k = l.fields.partition_point(|x| x.0 < at);
            l.ty[k] = f.ty(v);
        }
    }
    let ty = locals.iter().filter(|l| l.ok).flat_map(|l| l.ty.iter().copied()).collect();
    let subst = Subst::new(f.insts.len());
    let mut p = Promote { f, g, locals, root, ty, cur: vec![NONE; count as usize], touched: vec![], ends: Map::default(), phis: vec![], out: vec![], subst };
    p.run();
    true
}

impl Promote<'_> {
    fn side(&self, p: Value) -> Option<Root> {
        self.root.get(p.idx()).copied().flatten().filter(|r| self.locals[r.0 as usize].ok)
    }
    fn var(&self, (l, at): Root) -> u32 {
        let l = &self.locals[l as usize];
        l.first + l.fields.partition_point(|x| x.0 < at) as u32
    }
    fn make(&mut self, op: Op, ty: Option<Ty>) -> Value {
        self.f.insts.push(Inst { op, ty });
        Value(self.f.insts.len() as u32 - 1)
    }
    fn emit(&mut self, op: Op, ty: Option<Ty>) -> Value {
        let v = self.make(op, ty);
        self.out.push(v);
        v
    }
    /// The value as a register of another type of the same size.
    fn cast(&mut self, v: Value, to: Ty) -> Value {
        if self.f.ty(v) == to {
            return v;
        }
        self.emit(Op::Conv(Conv::Bitcast, v), Some(to))
    }

    fn read(&mut self, b: u32, var: u32) -> Value {
        if self.cur[var as usize] == NONE {
            let v = self.read_start(b, var);
            self.write(var, v);
        }
        Value(self.cur[var as usize])
    }
    fn write(&mut self, var: u32, v: Value) {
        if std::mem::replace(&mut self.cur[var as usize], v.0) == NONE {
            self.touched.push(var);
        }
    }
    /// The field's value where block `b` starts. Follows single predecessors upwards; where
    /// several meet, makes a phi whose inputs are found at the end.
    fn read_start(&mut self, mut b: u32, var: u32) -> Value {
        let mut path = vec![];
        let v = loop {
            match *self.g.preds(b) {
                [p] => {
                    if let Some(&v) = self.ends.get(&(p, var)) {
                        break v;
                    }
                    path.push(p);
                    b = p;
                }
                [] => {
                    let v = self.make(Op::Undef, Some(self.ty[var as usize]));
                    self.f.blocks[0].insert(0, v);
                    break v;
                }
                _ => {
                    let v = self.make(Op::Phi(vec![]), Some(self.ty[var as usize]));
                    self.phis.push((b, var, v));
                    // Other blocks may read the field there too.
                    break v;
                }
            }
        };
        for p in path {
            self.ends.insert((p, var), v);
        }
        v
    }

    fn run(&mut self) {
        let order = self.g.order.clone();
        for &b in &order {
            let insts = std::mem::take(&mut self.f.blocks[b as usize]);
            self.out = Vec::with_capacity(insts.len());
            for v in insts {
                self.inst(b, v);
            }
            let out = std::mem::take(&mut self.out);
            // Reads at the start of the function may have put values in front.
            self.f.blocks[b as usize].extend(out);
            for var in std::mem::take(&mut self.touched) {
                self.ends.insert((b, var), Value(self.cur[var as usize]));
                self.cur[var as usize] = NONE;
            }
        }
        let mut k = 0;
        while k < self.phis.len() {
            let (b, var, phi) = self.phis[k];
            let preds = self.g.preds(b).to_vec();
            let inputs = preds.into_iter().map(|p| (Block(p), self.end_of(p, var))).collect();
            self.f.insts[phi.idx()].op = Op::Phi(inputs);
            k += 1;
        }
        let phis: Vec<Value> = self.phis.iter().map(|p| p.2).collect();
        remove_trivial_phis(self.f, &mut self.subst, &phis);
        let mut at_start: Map<u32, Vec<Value>> = Map::default();
        for &(b, _, phi) in &self.phis {
            if self.subst.find(phi) == phi {
                at_start.entry(b).or_default().push(phi);
            }
        }
        for (b, mut phis) in at_start {
            let block = &mut self.f.blocks[b as usize];
            phis.append(block);
            *block = phis;
        }
        for &b in &order {
            for k in 0..self.f.blocks[b as usize].len() {
                let v = self.f.blocks[b as usize][k];
                self.f.insts[v.idx()].op.for_each_operand_mut(|x| *x = self.subst.find(*x));
            }
        }
    }
    fn end_of(&mut self, b: u32, var: u32) -> Value {
        if let Some(&v) = self.ends.get(&(b, var)) {
            return v;
        }
        let v = self.read_start(b, var);
        self.ends.insert((b, var), v);
        v
    }

    fn inst(&mut self, b: u32, v: Value) {
        let i = &self.f.insts[v.idx()];
        match i.op {
            Op::Load(p) if let Some(r) = self.side(p) => {
                let ty = i.ty.unwrap();
                let x = self.read(b, self.var(r));
                let x = self.cast(x, ty);
                self.subst.set(v, x);
            }
            Op::Store { ptr, val } if let Some(r) = self.side(ptr) => {
                let var = self.var(r);
                let x = self.cast(val, self.ty[var as usize]);
                self.write(var, x);
            }
            Op::Bin(..) | Op::Alloca { .. } if self.side(v).is_some() => {}
            Op::Gone(p) if self.side(p).is_some() => {}
            Op::MemSet { dst, byte, len } if let Some((l, at)) = self.side(dst) => {
                let (Op::Const(k), Op::Const(len)) = (&self.f.inst(byte).op, &self.f.inst(len).op) else { unreachable!() };
                let (k, len) = ((k & 0xff) * 0x0101_0101_0101_0101, *len as u32);
                for (f, _) in fields_in(&self.locals[l as usize].fields, at, len).to_vec() {
                    let var = self.var((l, f));
                    let ty = self.ty[var as usize];
                    let x = self.emit(Op::Const(k & crate::util::mask(ty)), Some(ty));
                    self.write(var, x);
                }
            }
            Op::MemCopy { dst, src, len } if self.side(dst).is_some() || self.side(src).is_some() => {
                let Op::Const(len) = self.f.inst(len).op else { unreachable!() };
                let (d, s) = (self.side(dst), self.side(src));
                let (l, base) = s.or(d).unwrap();
                let fields = fields_in(&self.locals[l as usize].fields, base, len as u32).to_vec();
                let mut vals = vec![];
                for &(at, _) in &fields {
                    let at = at - base;
                    vals.push(match (s, d) {
                        (Some((l, from)), _) => self.read(b, self.var((l, from + at))),
                        (None, Some((l, to))) => {
                            let ty = self.ty[self.var((l, to + at)) as usize];
                            let p = self.offset(src, at);
                            self.emit(Op::Load(p), Some(ty))
                        }
                        _ => unreachable!(),
                    });
                }
                for (x, &(at, _)) in vals.into_iter().zip(&fields) {
                    let at = at - base;
                    if let Some((l, to)) = d {
                        let var = self.var((l, to + at));
                        let x = self.cast(x, self.ty[var as usize]);
                        self.write(var, x);
                    } else if self.f.inst(x).op != Op::Undef {
                        let ptr = self.offset(dst, at);
                        self.emit(Op::Store { ptr, val: x }, None);
                    }
                }
            }
            Op::Suspend { .. } => {
                let Op::Suspend { live, .. } = &mut self.f.insts[v.idx()].op else { unreachable!() };
                let kept = std::mem::take(live).into_iter().filter(|x| self.side(*x).is_none()).collect();
                let Op::Suspend { live, .. } = &mut self.f.insts[v.idx()].op else { unreachable!() };
                *live = kept;
                self.out.push(v);
            }
            _ => self.out.push(v),
        }
    }
    fn offset(&mut self, p: Value, at: u32) -> Value {
        if at == 0 {
            return p;
        }
        let k = self.emit(Op::Const(at as u64), Some(Ty::I64));
        self.emit(Op::Bin(Bin::Add, p, k), Some(Ty::PTR))
    }
}

/// Replaces phis whose inputs are all one value, or the phi itself.
pub fn remove_trivial_phis(f: &mut Function, subst: &mut Subst, phis: &[Value]) {
    let mut changed = true;
    while changed {
        changed = false;
        for &p in phis {
            if subst.find(p) != p {
                continue;
            }
            let Op::Phi(inputs) = &f.insts[p.idx()].op else { continue };
            let mut one = None;
            let same = inputs.iter().all(|i| {
                let x = subst.find(i.1);
                x == p || *one.get_or_insert(x) == x
            });
            if let (true, Some(x)) = (same, one) {
                subst.set(p, x);
                changed = true;
            }
        }
    }
}
