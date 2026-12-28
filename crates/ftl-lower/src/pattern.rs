//! Patterns: first everything that can fail is looked at, then names are bound.

use ftl_ir::{Bin, Block, Cmp, Op, Ty as I, Value as V};
use ftl_syntax::Kind as K;
use ftl_types::tree::{By, Id, P, Pid};
use ftl_types::ty::*;

use crate::body::{F, Place, Val};
use crate::{Abi, Tag};

#[derive(Clone, Copy, PartialEq)]
enum Bind {
    /// Copies values, which still belong to where they come from.
    Copy,
    /// Makes the names the owners.
    Claim,
    Both,
}

impl F<'_, '_> {
    pub fn is_variant(&mut self, p: &Place, v: u32) -> V {
        let l = self.layout(p.ty);
        // `Ok` of a `Result<Infallible, E>`, which the layout does not know about.
        if !self.can_exist(p.ty, v) {
            return self.int(I::I8, 0);
        }
        match &l.tag {
            Tag::None => self.int(I::I8, 1),
            Tag::At(at, size, values) if *size <= 8 => {
                let i = tag_ty(*size);
                let q = self.offset(p.addr, *at);
                let x = self.load(q, i);
                let y = self.int(i, values[v as usize] as u64);
                self.cmp(Cmp::Eq, x, y)
            }
            Tag::At(at, _, values) => {
                let (q, n) = (self.offset(p.addr, *at), values[v as usize]);
                self.is_wide(q, n)
            }
            Tag::Niche { niche, data, values } => {
                if niche.size > 8 {
                    let q = self.offset(p.addr, niche.at);
                    if v != *data {
                        return self.is_wide(q, values[v as usize]);
                    }
                    let mut other = self.int(I::I8, 0);
                    for (k, &n) in values.iter().enumerate() {
                        if k as u32 != *data && self.can_exist(p.ty, k as u32) {
                            let x = self.is_wide(q, n);
                            other = self.bin(Bin::Or, other, x);
                        }
                    }
                    let zero = self.int(I::I8, 0);
                    return self.cmp(Cmp::Eq, other, zero);
                }
                let i = tag_ty(niche.size);
                let q = self.offset(p.addr, niche.at);
                let x = self.load(q, i);
                if v != *data {
                    let y = self.int(i, values[v as usize] as u64);
                    return self.cmp(Cmp::Eq, x, y);
                }
                let free = l.niche.map_or(0, |n| n.free());
                let others = niche.free() - free;
                let first = self.int(i, niche.take(others).0 as u64);
                if others == 1 {
                    return self.cmp(Cmp::Ne, x, first);
                }
                let at = self.bin(Bin::Sub, x, first);
                let n = self.int(i, others as u64);
                self.cmp(Cmp::Uge, at, n)
            }
        }
    }
    /// Whether the 16 bytes there are this number.
    fn is_wide(&mut self, at: V, n: u128) -> V {
        let high = self.offset(at, 8);
        let (x, y) = (self.load(at, I::I64), self.load(high, I::I64));
        let (a, b) = (self.word(n as u64), self.word((n >> 64) as u64));
        let (a, b) = (self.cmp(Cmp::Eq, x, a), self.cmp(Cmp::Eq, y, b));
        self.bin(Bin::And, a, b)
    }
    /// A discriminant of this type as a value.
    pub fn known_discriminant(&mut self, t: Ty, v: u128) -> Val {
        match self.layout(t).abi {
            Abi::One(i) => Val::One(self.int(i, v as u64)),
            _ => Val::Two(self.word(v as u64), self.word((v >> 64) as u64)),
        }
    }
    /// Writes down which variant an enum is.
    pub fn set_variant(&mut self, p: &Place, v: u32) {
        let l = self.layout(p.ty);
        let (at, size, value) = match &l.tag {
            Tag::None => return,
            Tag::At(at, size, values) => (*at, *size, values[v as usize]),
            Tag::Niche { data, .. } if v == *data => return,
            Tag::Niche { niche, values, .. } => (niche.at, niche.size, values[v as usize]),
        };
        let q = self.offset(p.addr, at);
        let x = self.int(tag_ty(size.min(8)), value as u64);
        self.store(q, x);
        if size == 16 {
            let q = self.offset(q, 8);
            let x = self.word((value >> 64) as u64);
            self.store(q, x);
        }
    }
    /// The discriminant of an enum as a value of the type that it has.
    pub fn discriminant(&mut self, p: &Place) -> Val {
        let Kind::Adt(d, _) = self.kind(p.ty) else {
            return Val::One(self.int(I::I8, 0));
        };
        let t = self.l.c.discriminant(d);
        let l = self.layout(p.ty);
        let all = self.l.discriminants(d);
        // `mem::discriminant` of what is no enum.
        if all.is_empty() {
            return self.known_discriminant(t, 0);
        }
        let Abi::One(to) = self.layout(t).abi else {
            return match &l.tag {
                Tag::At(at, 16, _) => {
                    let q = self.offset(p.addr, *at);
                    let high = self.offset(q, 8);
                    Val::Two(self.load(q, I::I64), self.load(high, I::I64))
                }
                // There is only one that can exist, as such an enum has no niche for its tag.
                _ => {
                    let v = (0..all.len()).find(|&v| self.can_exist(p.ty, v as u32)).unwrap_or(0);
                    self.known_discriminant(t, all[v])
                }
            };
        };
        match &l.tag {
            Tag::At(at, size, _) => {
                let q = self.offset(p.addr, *at);
                let x = self.load(q, tag_ty(*size));
                let signed = matches!(self.kind(t), Kind::Prim(3..=8)) && all.iter().any(|&v| (v as i128) < 0);
                Val::One(self.resize(x, to, signed))
            }
            Tag::None => {
                let k = l.variants.iter().zip(&all).position(|_| true).unwrap_or(0);
                // The only variant that can exist.
                let v = (0..all.len()).find(|&v| self.can_exist(p.ty, v as u32)).unwrap_or(k);
                Val::One(self.int(to, all.get(v).copied().unwrap_or(0) as u64))
            }
            Tag::Niche { data, .. } => {
                let mut out = self.int(to, all[*data as usize] as u64);
                for v in 0..all.len() as u32 {
                    if v != *data && self.can_exist(p.ty, v) {
                        let is = self.is_variant(p, v);
                        let x = self.int(to, all[v as usize] as u64);
                        out = self.emit(Op::Select { cond: is, t: x, f: out }, to);
                    }
                }
                Val::One(out)
            }
        }
    }
    pub fn can_exist(&mut self, t: Ty, v: u32) -> bool {
        let Kind::Adt(d, args) = self.kind(t) else { return true };
        let v = self.l.variants(d)[v as usize];
        !self.l.field_types(v, args).into_iter().any(|t| self.layout(t).never)
    }

    /// Goes to `no` if a value does not match.
    pub fn test(&mut self, p: Pid, place: &Place, no: Block) {
        let tree = self.tree.clone();
        match &tree.pats[p as usize].p {
            P::Wild | P::Bind(_, _, None) => {}
            P::Bind(_, _, Some(s)) => self.test(*s, place, no),
            P::Deref(s) => {
                let q = self.behind(place);
                self.test(*s, &q, no);
            }
            P::Value(x) => {
                let same = self.is_value(*x, place);
                self.require(same, no);
            }
            P::Range(a, b, closed) => {
                let v = self.load_val(place.addr, place.ty);
                for (x, op) in [(a, K::Ge), (b, if *closed { K::Le } else { K::Lt })] {
                    if let Some(x) = x {
                        let y = self.value(*x);
                        if let Val::One(ok) = self.binary(op, v, y, place.ty, place.ty) {
                            self.require(ok, no);
                        }
                    }
                }
            }
            P::Tuple(l) => {
                for &(k, s) in l {
                    if self.can_fail(s) {
                        let q = self.field(place, k);
                        self.test(s, &q, no);
                    }
                }
            }
            P::Adt(d, l) => {
                let v = (self.l.c.r.defs[*d as usize].kind == K::Variant).then(|| self.l.variant_index(*d));
                if let Some(v) = v {
                    if !self.can_exist(place.ty, v) {
                        self.br(no);
                        self.at = self.new_block();
                    } else {
                        let is = self.is_variant(place, v);
                        self.require(is, no);
                    }
                }
                for &(k, s) in l {
                    if self.can_fail(s) {
                        let q = self.part(place, v, k);
                        self.test(s, &q, no);
                    }
                }
            }
            P::Slice(a, r, b) => {
                let n = (a.len() + b.len()) as u64;
                if let Kind::Slice(_) = self.kind(place.ty) {
                    let len = place.meta.unwrap();
                    let n = self.word(n);
                    let ok = self.cmp(if r.is_some() { Cmp::Uge } else { Cmp::Eq }, len, n);
                    self.require(ok, no);
                }
                for (s, q) in self.elements(place, a, *r, b) {
                    self.test(s, &q, no);
                }
            }
            P::Or(l) if let Some(&k) = self.choice.get(&p) => self.test(l[k], place, no),
            P::Or(l) => {
                let yes = self.new_block();
                for (k, &s) in l.iter().enumerate() {
                    if k + 1 == l.len() {
                        self.test(s, place, no);
                        self.br(yes);
                    } else {
                        let next = self.new_block();
                        self.test(s, place, next);
                        self.br(yes);
                        self.at = next;
                    }
                }
                self.at = yes;
            }
        }
    }
    fn require(&mut self, ok: V, no: Block) {
        let yes = self.new_block();
        self.cond_br(ok, yes, no);
        self.enter(yes);
    }
    fn can_fail(&self, p: Pid) -> bool {
        !matches!(self.tree.pats[p as usize].p, P::Wild | P::Bind(_, _, None))
    }
    fn part(&mut self, place: &Place, v: Option<u32>, k: u32) -> Place {
        match v {
            Some(v) => self.variant_field(place, v, k),
            None => self.field(place, k),
        }
    }
    /// What a reference or box in this place points to.
    fn behind(&mut self, place: &Place) -> Place {
        if self.l.is_box(place.ty) {
            return self.in_box(place);
        }
        let to = self.l.pointee(place.ty);
        let v = self.load_val(place.addr, place.ty);
        self.pointed(v, to)
    }
    /// The parts of an array or slice that a pattern names.
    fn elements(&mut self, place: &Place, a: &[Pid], r: Option<Pid>, b: &[Pid]) -> Vec<(Pid, Place)> {
        let mut out = vec![];
        let (one, fixed) = match self.kind(place.ty) {
            Kind::Slice(t) => (t, None),
            Kind::Array(t, n) => (t, if let Kind::Const(n) = self.kind(n) { Some(n) } else { None }),
            _ => return out,
        };
        let size = self.layout(one).size;
        let place_of = |s: &mut Self, k: u64, addr: V| {
            let mut path = place.path.clone();
            if let (Some((_, p)), Some(_)) = (&mut path, fixed) {
                p.push(k as u32);
            }
            let _ = s;
            Place { addr, meta: None, ty: one, path: if fixed.is_some() { path } else { None } }
        };
        for (k, &p) in a.iter().enumerate() {
            let addr = self.offset(place.addr, k as u64 * size);
            let q = place_of(self, k as u64, addr);
            out.push((p, q));
        }
        let ends = (a.len() + b.len()) as u64;
        let start = self.offset(place.addr, a.len() as u64 * size);
        if let Some(r) = r
            && !matches!(self.tree.pats[r as usize].p, P::Wild)
        {
            let q = match fixed {
                Some(n) => {
                    let n = self.l.c.t.make(Kind::Const(n - ends));
                    let ty = self.l.c.t.make(Kind::Array(one, n));
                    Place { addr: start, meta: None, ty, path: None }
                }
                None => {
                    let ends = self.word(ends);
                    let n = self.bin(Bin::Sub, place.meta.unwrap(), ends);
                    Place { addr: start, meta: Some(n), ty: place.ty, path: None }
                }
            };
            out.push((r, q));
        }
        for (k, &p) in b.iter().enumerate() {
            let back = (b.len() - k) as u64;
            let (k, addr) = match fixed {
                Some(n) => (n - back, self.offset(place.addr, (n - back) * size)),
                None => {
                    let back = self.word(back);
                    let i = self.bin(Bin::Sub, place.meta.unwrap(), back);
                    (0, self.element(place.addr, i, one))
                }
            };
            let q = place_of(self, k, addr);
            out.push((p, q));
        }
        out
    }
    /// Whether a place has the value of a constant.
    fn is_value(&mut self, x: Id, place: &Place) -> V {
        if let Kind::Prim(p) = self.kind(place.ty)
            && p != 2
        {
            let v = self.load_val(place.addr, place.ty);
            let y = self.value(x);
            let Val::One(v) = self.binary(K::Eq, v, y, place.ty, place.ty) else { unreachable!() };
            return v;
        }
        let c = self.place(x);
        let mut c = c;
        while let (Kind::Ref(_, to), false) = (self.kind(c.ty), matches!(self.kind(place.ty), Kind::Ref(..))) {
            let v = self.load_val(c.addr, c.ty);
            c = self.pointed(v, to);
        }
        self.same(place, &c)
    }
    /// Compares two values of one type as `==` does.
    fn same(&mut self, a: &Place, b: &Place) -> V {
        // `b"ab"` for a slice.
        if let (Kind::Slice(_), Kind::Array(_, n)) = (self.kind(a.ty), self.kind(b.ty))
            && let Kind::Const(n) = self.kind(n)
        {
            let n = self.word(n);
            return self.same(a, &Place { addr: b.addr, meta: Some(n), ty: a.ty, path: None });
        }
        match self.kind(a.ty) {
            Kind::Ref(..) => {
                let (x, y) = (self.behind(a), self.behind(b));
                self.same(&x, &y)
            }
            Kind::Prim(2) => self.same_bytes(a, b),
            Kind::Slice(t) if t == U8 => self.same_bytes(a, b),
            Kind::Prim(_) | Kind::Ptr(..) => {
                let (x, y) = (self.load_val(a.addr, a.ty), self.load_val(b.addr, b.ty));
                match self.binary(K::Eq, x, y, a.ty, a.ty) {
                    Val::One(v) => v,
                    _ => self.int(I::I8, 1),
                }
            }
            _ => {
                let f = self.l.method(self.l.c.lang.partial_eq, "eq");
                let l = self.l.c.t.list(&[a.ty, a.ty]);
                let (x, y) = (self.pointer(a), self.pointer(b));
                match self.call_fn(f, l, vec![(x, ERROR), (y, ERROR)], BOOL, None) {
                    Val::One(v) => v,
                    _ => self.int(I::I8, 1),
                }
            }
        }
    }
    fn same_bytes(&mut self, a: &Place, b: &Place) -> V {
        let out = self.alloca(1, 1);
        let zero = self.int(I::I8, 0);
        self.store(out, zero);
        let (n, m) = (a.meta.unwrap(), b.meta.unwrap());
        let (yes, end) = (self.new_block(), self.new_block());
        let same = self.cmp(Cmp::Eq, n, m);
        self.cond_br(same, yes, end);
        self.at = yes;
        let r = self.library("memcmp", &[a.addr, b.addr, n], Some(I::I32));
        let zero = self.int(I::I32, 0);
        let same = self.cmp(Cmp::Eq, r, zero);
        self.store(out, same);
        self.br(end);
        self.at = end;
        self.load(out, I::I8)
    }

    // Names.

    /// Makes places for all names of a pattern, and binds them.
    pub fn bind_all(&mut self, p: Pid, place: &Place) {
        self.declare(p);
        self.bind(p, place, Bind::Both);
    }
    pub fn declare(&mut self, p: Pid) {
        let tree = self.tree.clone();
        match &tree.pats[p as usize].p {
            P::Bind(l, by, s) => {
                let l = *l;
                let t = self.mono(tree.pats[p as usize].ty);
                let t = match by {
                    By::Value => t,
                    By::Ref => self.l.c.t.make(Kind::Ref(false, t)),
                    By::RefMut => self.l.c.t.make(Kind::Ref(true, t)),
                };
                let addr = self.temp(t);
                self.new_local(l, addr, t, false);
                if let Some(s) = s {
                    self.declare(*s);
                }
            }
            P::Adt(_, l) | P::Tuple(l) => l.iter().for_each(|x| self.declare(x.1)),
            P::Slice(a, r, b) => a.iter().chain(r).chain(b).for_each(|&x| self.declare(x)),
            // All alternatives have the same names.
            P::Or(l) => {
                self.declare(l[0]);
                for &x in &l[1..] {
                    self.same_names(l[0], x);
                }
            }
            P::Deref(x) => self.declare(*x),
            P::Wild | P::Value(_) | P::Range(..) => {}
        }
    }
    /// Names in one alternative have numbers of their own; they share the places of the first.
    fn same_names(&mut self, first: Pid, other: Pid) {
        let (mut a, mut b) = (vec![], vec![]);
        self.names_of(first, &mut a);
        self.names_of(other, &mut b);
        for l in b {
            if self.locals.contains_key(&l) && a.contains(&l) {
                continue;
            }
            let name = |s: &Self, l: u32| {
                let (x, tok) = s.l.c.r.locals[l as usize];
                s.l.c.r.ast(x).tokens.data[tok as usize]
            };
            if let Some(&k) = a.iter().find(|&&k| name(self, k) == name(self, l)) {
                let p = self.locals[&k].clone();
                self.locals.insert(l, p);
            }
        }
    }
    fn names_of(&self, p: Pid, out: &mut Vec<u32>) {
        match &self.tree.pats[p as usize].p {
            P::Bind(l, _, s) => {
                out.push(*l);
                if let Some(s) = s {
                    self.names_of(*s, out);
                }
            }
            P::Adt(_, l) | P::Tuple(l) => l.iter().for_each(|x| self.names_of(x.1, out)),
            P::Slice(a, r, b) => a.iter().chain(r).chain(b).for_each(|&x| self.names_of(x, out)),
            P::Or(l) => l.iter().for_each(|&x| self.names_of(x, out)),
            P::Deref(x) => self.names_of(*x, out),
            P::Wild | P::Value(_) | P::Range(..) => {}
        }
    }
    /// Whether a pattern has names that may change the value.
    pub fn changes(&self, p: Pid) -> bool {
        match &self.tree.pats[p as usize].p {
            P::Bind(_, by, s) => *by == By::RefMut || s.is_some_and(|s| self.changes(s)),
            P::Adt(_, l) | P::Tuple(l) => l.iter().any(|x| self.changes(x.1)),
            P::Slice(a, r, b) => a.iter().chain(r).chain(b).any(|&x| self.changes(x)),
            P::Or(l) => l.iter().any(|&x| self.changes(x)),
            P::Deref(x) => self.changes(*x),
            P::Wild | P::Value(_) | P::Range(..) => false,
        }
    }
    /// Whether a pattern has names that refer to the value.
    pub fn refers(&self, p: Pid) -> bool {
        match &self.tree.pats[p as usize].p {
            P::Bind(_, by, s) => *by != By::Value || s.is_some_and(|s| self.refers(s)),
            P::Adt(_, l) | P::Tuple(l) => l.iter().any(|x| self.refers(x.1)),
            P::Slice(a, r, b) => a.iter().chain(r).chain(b).any(|&x| self.refers(x)),
            P::Or(l) => l.iter().any(|&x| self.refers(x)),
            P::Deref(x) => self.refers(*x),
            P::Wild | P::Value(_) | P::Range(..) => false,
        }
    }
    fn bind(&mut self, p: Pid, place: &Place, how: Bind) {
        let tree = self.tree.clone();
        match &tree.pats[p as usize].p {
            P::Bind(l, by, s) => {
                let (to, var) = self.locals[l].clone();
                match by {
                    By::Value => {
                        if how != Bind::Claim {
                            let v = self.load_val(place.addr, place.ty);
                            self.store_val(to.addr, v, place.ty);
                        }
                        if how != Bind::Copy {
                            self.moved(place);
                            if let Some(v) = var {
                                self.set_flags(v, &[], true);
                            }
                        }
                    }
                    _ if how != Bind::Claim => {
                        let v = self.pointer(place);
                        self.store_val(to.addr, v, to.ty);
                    }
                    _ => {}
                }
                if let Some(s) = s {
                    self.bind(*s, place, how);
                }
            }
            P::Tuple(l) => {
                for &(k, s) in l {
                    if self.binds(s) {
                        let q = self.field(place, k);
                        self.bind(s, &q, how);
                    }
                }
            }
            P::Adt(d, l) => {
                let v = (self.l.c.r.defs[*d as usize].kind == K::Variant).then(|| self.l.variant_index(*d));
                for &(k, s) in l {
                    if self.binds(s) {
                        let q = self.part(place, v, k);
                        self.bind(s, &q, how);
                    }
                }
            }
            P::Slice(a, r, b) => {
                for (s, q) in self.elements(place, a, *r, b) {
                    if self.binds(s) {
                        self.bind(s, &q, how);
                    }
                }
                // The part of an array that `..` is: its elements have places in the array, too.
                if let (Some(r), Kind::Array(t, n), Some((v, path))) = (r, self.kind(place.ty), &place.path)
                    && how != Bind::Copy
                    && let P::Bind(_, By::Value, _) = tree.pats[*r as usize].p
                    && let Kind::Const(n) = self.kind(n)
                {
                    for k in a.len() as u32..n as u32 - b.len() as u32 {
                        let path = [&path[..], &[k]].concat();
                        self.moved(&Place { addr: place.addr, meta: None, ty: t, path: Some((*v, path)) });
                    }
                }
            }
            P::Deref(s) => {
                if self.binds(*s) {
                    let q = self.behind(place);
                    self.bind(*s, &q, how);
                }
            }
            P::Or(l) if let Some(&k) = self.choice.get(&p) => self.bind(l[k], place, how),
            P::Or(l) => {
                if !self.binds(l[0]) {
                    return;
                }
                let end = self.new_block();
                for (k, &s) in l.iter().enumerate() {
                    let next = self.new_block();
                    if k + 1 < l.len() {
                        self.test(s, place, next);
                    }
                    self.bind(s, place, how);
                    self.br(end);
                    self.at = next;
                }
                self.stop();
                self.at = end;
            }
            P::Wild | P::Value(_) | P::Range(..) => {}
        }
    }
    /// All ways to take one alternative of each `|` that has names, in the order they are tried.
    fn ways(&self, p: Pid) -> Vec<Vec<(Pid, usize)>> {
        let mut out = vec![vec![]];
        let mut each = |x: Pid| {
            let more = self.ways(x);
            if more.len() > 1 && out.len() <= 256 {
                out = out.iter().flat_map(|a: &Vec<_>| more.iter().map(move |b| [&a[..], b].concat())).collect();
            }
        };
        match &self.tree.pats[p as usize].p {
            P::Bind(_, _, Some(x)) | P::Deref(x) => each(*x),
            P::Adt(_, l) | P::Tuple(l) => l.iter().for_each(|x| each(x.1)),
            P::Slice(a, r, b) => a.iter().chain(r).chain(b).for_each(|&x| each(x)),
            // Without names it is only seen if two match: `_ | _`.
            P::Or(l) if self.binds(p) || l.iter().any(|&x| matches!(self.tree.pats[x as usize].p, P::Wild)) => {
                return l.iter().enumerate().flat_map(|(k, &x)| self.ways(x).into_iter().map(move |w| [&[(p, k)][..], &w].concat())).collect();
            }
            _ => {}
        }
        out
    }
    fn binds(&self, p: Pid) -> bool {
        let mut all = vec![];
        self.names_of(p, &mut all);
        !all.is_empty()
    }

    pub fn match_(&mut self, keep: Option<usize>, on: Id, arms: &[(Pid, Option<Id>, Id)], dst: V) {
        let place = self.place_to_match(on, &arms.iter().map(|a| a.0).collect::<Vec<_>>());
        let end = self.new_block();
        // If a guard says no, the next alternative that matches is tried, with its own names.
        let mut all = vec![];
        for &(p, guard, body) in arms {
            let ways = if guard.is_some() { self.ways(p) } else { vec![] };
            if (2..=256).contains(&ways.len()) {
                all.extend(ways.into_iter().map(|w| (p, guard, body, w)));
            } else {
                all.push((p, guard, body, vec![]));
            }
        }
        for (k, (p, guard, body, way)) in all.iter().enumerate() {
            let (p, guard, body) = (*p, *guard, *body);
            self.choice.extend(way.iter().copied());
            let next = self.new_block();
            self.scopes.push(vec![]);
            let depth = self.scopes.len() - 1;
            let old = (std::mem::replace(&mut self.block, depth), std::mem::replace(&mut self.temps, depth));
            // The last one matches if no other did.
            if k + 1 < all.len() || guard.is_some() {
                self.test(p, &place, next);
            }
            match guard {
                None => self.bind_all(p, &place),
                Some(g) => {
                    self.declare(p);
                    self.bind(p, &place, Bind::Copy);
                    let no = self.new_block();
                    if self.has_let(g) {
                        self.condition(g, no);
                    } else {
                        // What the guard makes is gone when the arm begins.
                        self.scopes.push(vec![]);
                        self.temps = depth + 1;
                        let not = self.new_block();
                        self.condition(g, not);
                        self.leave(depth + 1);
                        let yes = self.at;
                        self.at = not;
                        self.leave(depth + 1);
                        self.br(no);
                        self.at = yes;
                        self.scopes.pop();
                    }
                    let yes = self.at;
                    self.at = no;
                    self.leave(depth);
                    self.br(next);
                    self.at = yes;
                    self.bind(p, &place, Bind::Claim);
                }
            }
            way.iter().for_each(|w| {
                self.choice.remove(&w.0);
            });
            self.temps = old.1;
            self.scope(|s| s.kept_in(keep, body, dst));
            self.leave(depth);
            self.scopes.pop();
            self.block = old.0;
            self.br(end);
            self.resume(next);
        }
        self.stop();
        self.at = end;
    }
}

pub fn tag_ty(size: u32) -> I {
    match size {
        1 => I::I8,
        2 => I::I16,
        4 => I::I32,
        _ => I::I64,
    }
}
