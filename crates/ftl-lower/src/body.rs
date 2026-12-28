//! One function at a time: places, values, control flow and calls.

use std::collections::BTreeSet;
use std::rc::Rc;

use ftl_ir::{Bin, Block, Callee, Cmp, Function, Op, Param, Sig, Sym, Ty as I, Value as V};
use ftl_resolve::Map;
use ftl_syntax::Kind as K;
use ftl_types::tree::{By, E, Future, Id, Pid, Stmt, Tree};
use ftl_types::ty::*;

use crate::capture::How;
use crate::known::Known;
use crate::{Abi, Item, Layout, Low, Target};

/// From so many numbers on, an array of them is data.
const TABLE: usize = 8;

#[derive(Clone, Copy, Debug)]
pub enum Val {
    None,
    One(V),
    Two(V, V),
    /// The bytes are at this address, and belong to whoever gets the value.
    Mem(V),
}

/// A field, or a variant's field, or what a `Box` points to.
pub type Step = u32;
pub const IN_BOX: Step = u32::MAX;
pub fn in_variant(v: u32, k: u32) -> Step {
    (v + 1) << 16 | k
}

/// Where a value is.
#[derive(Clone, Debug)]
pub struct Place {
    pub addr: V,
    pub meta: Option<V>,
    pub ty: Ty,
    /// The variable that it is a part of, if values can be moved out of it.
    pub path: Option<(u32, Vec<Step>)>,
}

/// Something that is destroyed at the end of a scope.
pub struct Var {
    pub addr: V,
    pub ty: Ty,
    /// Whether the variable, and each part that something moves out, has a value.
    pub flags: Vec<Flag>,
    pub kept: Kept,
    /// Memory with the address that the value goes to if there is a panic, instead of being destroyed.
    pub back: Option<V>,
}
pub struct Flag {
    pub path: Vec<Step>,
    pub set: V,
    /// The same again for the code for panics. The optimizer knows all about `set`, and nothing
    /// about this.
    pub mark: Option<V>,
}
/// How the code for panics finds a variable.
#[derive(Clone, Copy)]
pub enum Kept {
    At(V, u64),
    /// Its address is in this memory.
    In(V),
}

pub struct Target_ {
    id: u32,
    out: Block,
    again: Option<Block>,
    dst: Option<V>,
    depth: usize,
}

pub struct F<'x, 'a> {
    pub l: &'x mut Low<'a>,
    pub f: Function,
    pub at: Block,
    pub tree: Rc<Tree>,
    pub args: List,
    pub locals: Map<u32, (Place, Option<u32>)>,
    /// The alternative of a `|` in a pattern that is being tried.
    pub choice: Map<Pid, usize>,
    pub vars: Vec<Var>,
    /// All of them; a panic destroys those that have a value from the last one on.
    pub order: Vec<u32>,
    /// The variables of each scope that has not ended.
    pub scopes: Vec<Vec<u32>>,
    /// The scopes for temporaries, and for those that `let` keeps.
    pub temps: usize,
    pub block: usize,
    /// Set just before the value of a `let` is lowered: the scope that keeps what its parts refer to.
    keep: Option<usize>,
    /// The scope for the value that the next place is in, if it lives longer than other temporaries.
    pub extend: Option<usize>,
    /// Whether the next expression, and the one that is being made, is all of what a scope for
    /// temporaries is for. Its operands are among those then.
    pub next_is_whole: bool,
    is_whole: bool,
    targets: Vec<Target_>,
    pub ret: Option<(Block, Option<V>)>,
    /// Parts of variables that are moved out; found while making the body.
    pub partial: BTreeSet<(u32, Vec<Step>)>,
    pub again: bool,
    /// In a closure: its number, and where its captures are.
    pub inside: Option<(u32, Place)>,
    /// Places that stand for captured values of which the closure has only parts.
    parts: Map<V, (u32, Vec<u32>)>,
    pub edition: u32,
    pub known: Known,
    /// How many functions around this place are written in place of a call, and how much of that
    /// there is in all.
    pub nested: u32,
    pub added: u32,
    /// The place of the call of this function, if it is one with `#[track_caller]`.
    pub caller: Option<V>,
    /// The expression whose place in the source counts for calls.
    pub here: Id,
    /// No panic needs code here.
    pub calm: bool,
    /// A panic that would leave the function stops the program.
    pub stops: bool,
    /// Where that code begins, and whether a panic ends there.
    pub pad: Option<(Block, bool)>,
    /// While that code is written.
    pub landed: bool,
    /// Elements that are being destroyed: where the address, the number and the current one are.
    pub rest: Option<(V, V, V, Ty)>,
    /// In the body of a future.
    pub poll: Option<crate::future::Poll>,
}

impl<'x, 'a> F<'x, 'a> {
    pub fn new(l: &'x mut Low<'a>, sig: Sig, tree: Rc<Tree>, args: List) -> Self {
        let mut f = Function::new(sig);
        f.new_block();
        let edition = l.c.r.s.crates[l.c.r.defs[tree.owner as usize].krate as usize].unit.edition;
        let at = f.new_block();
        let calm = !l.unwinds;
        F {
            l,
            f,
            at,
            tree,
            args,
            locals: Map::default(),
            choice: Map::default(),
            vars: vec![],
            order: vec![],
            scopes: vec![vec![]],
            temps: 0,
            block: 0,
            keep: None,
            extend: None,
            next_is_whole: false,
            is_whole: false,
            targets: vec![],
            ret: None,
            partial: BTreeSet::new(),
            again: false,
            inside: None,
            parts: Map::default(),
            edition,
            known: Known::default(),
            nested: 0,
            added: 0,
            caller: None,
            here: Id::MAX,
            calm,
            stops: false,
            pad: None,
            landed: false,
            rest: None,
            poll: None,
        }
    }
    /// Block 0 has only the memory of variables, and leads to the first real one.
    pub fn done(mut self) -> Function {
        if self.pad.is_none() {
            self.land();
        }
        self.known.sweep(&mut self.f);
        let body = Block(1);
        let go = match self.pad {
            Some(p) => Op::Pads { body, pads: [p].into() },
            None => Op::Br(body),
        };
        self.f.push(Block(0), go, None);
        self.f.prune();
        self.f
    }

    // Small things.

    pub fn word(&mut self, v: u64) -> V {
        self.int(I::I64, v)
    }
    pub fn temp(&mut self, t: Ty) -> V {
        let l = self.layout(t);
        self.alloca(l.size, l.align)
    }
    pub fn sym(&mut self, i: Item) -> V {
        let s = self.l.sym(i);
        self.emit(Op::SymAddr(s), I::I64)
    }
    pub fn new_block(&mut self) -> Block {
        self.f.new_block()
    }
    /// What follows is never reached.
    pub fn stop(&mut self) {
        self.effect(Op::Unreachable);
        self.at = self.new_block();
    }
    pub fn trap(&mut self) {
        self.effect(Op::Trap);
        self.stop();
    }
    pub fn layout(&mut self, t: Ty) -> Rc<Layout> {
        self.l.layout(t)
    }
    pub fn mono(&mut self, t: Ty) -> Ty {
        self.l.mono(t, self.args)
    }
    pub fn ty(&mut self, id: Id) -> Ty {
        let t = self.tree.exprs[id as usize].ty;
        self.l.mono(t, self.args)
    }
    pub fn kind(&self, t: Ty) -> Kind {
        self.l.c.t.kind(t)
    }

    // Values in memory.

    pub fn load_val(&mut self, p: V, t: Ty) -> Val {
        match self.layout(t).abi {
            Abi::None => Val::None,
            Abi::One(i) => Val::One(self.load(p, i)),
            Abi::Two(a, b, at) => {
                let x = self.load(p, a);
                let q = self.offset(p, at as u64);
                Val::Two(x, self.load(q, b))
            }
            Abi::Memory => Val::Mem(p),
        }
    }
    pub fn store_val(&mut self, p: V, v: Val, t: Ty) {
        match v {
            Val::None => {}
            Val::One(x) => self.store(p, x),
            Val::Two(x, y) => {
                self.store(p, x);
                let Abi::Two(_, _, at) = self.layout(t).abi else { return self.problem("a pair of another shape") };
                let q = self.offset(p, at as u64);
                self.store(q, y);
            }
            Val::Mem(q) => {
                let n = self.layout(t).size;
                self.copy(p, q, n);
            }
        }
    }
    /// The address of a value, which is put into memory if it is not there.
    pub fn in_memory(&mut self, v: Val, t: Ty) -> V {
        if let Val::Mem(p) = v {
            return p;
        }
        let p = self.temp(t);
        self.store_val(p, v, t);
        p
    }
    pub fn nothing(&mut self, t: Ty, to: Option<V>) -> Val {
        match to {
            Some(p) => Val::Mem(p),
            None => self.anything(t),
        }
    }
    /// Some value of a type, for code that is never reached.
    pub fn anything(&mut self, t: Ty) -> Val {
        match self.layout(t).abi {
            Abi::None => Val::None,
            Abi::One(i) => Val::One(self.int(i, 0)),
            Abi::Two(a, b, _) => {
                let x = self.int(a, 0);
                Val::Two(x, self.int(b, 0))
            }
            Abi::Memory => Val::Mem(self.temp(t)),
        }
    }
    pub fn at_addr(&self, addr: V, ty: Ty) -> Place {
        Place { addr, meta: None, ty, path: None }
    }
    /// What a pointer value points to.
    pub fn pointed(&mut self, v: Val, ty: Ty) -> Place {
        match v {
            Val::One(p) => Place { addr: p, meta: None, ty, path: None },
            Val::Two(p, m) => Place { addr: p, meta: Some(m), ty, path: None },
            _ => {
                self.problem("a pointer without a value");
                let addr = self.word(0);
                self.at_addr(addr, ty)
            }
        }
    }
    pub fn pointer(&mut self, p: &Place) -> Val {
        match p.meta {
            Some(m) => Val::Two(p.addr, m),
            None => Val::One(p.addr),
        }
    }
    pub fn field(&mut self, p: &Place, k: u32) -> Place {
        let fields = self.field_types(p.ty);
        let Some(&ty) = fields.get(k as usize) else {
            self.problem("a field that does not exist");
            return p.clone();
        };
        if let Some(q) = self.part_of_parts(p, k, ty) {
            return q;
        }
        let l = self.layout(p.ty);
        let mut path = p.path.clone();
        if let Some((_, s)) = &mut path {
            s.push(k);
        }
        let Some(&at) = l.fields.get(k as usize) else {
            let what = format!("the layout of {}", self.l.c.show(p.ty));
            self.problem(&what);
            return p.clone();
        };
        let last = !l.sized && !self.layout(ty).sized;
        if last {
            let tail = self.l.tail(ty);
            if let (Kind::Dyn(..), Some(meta)) = (self.kind(tail), p.meta) {
                // Its place depends on the alignment of what it is.
                let q = self.offset(meta, 16);
                let align = self.load(q, I::I64);
                let align = self.at_most_packed(p.ty, align);
                let one = self.word(1);
                let less = self.bin(Bin::Sub, align, one);
                let start = self.word(at);
                let sum = self.bin(Bin::Add, start, less);
                let zero = self.word(0);
                let mask = self.bin(Bin::Sub, zero, align);
                let at = self.bin(Bin::And, sum, mask);
                let addr = self.bin(Bin::Add, p.addr, at);
                return Place { addr, meta: p.meta, ty, path };
            }
        }
        Place { addr: self.offset(p.addr, at), meta: if last { p.meta } else { None }, ty, path }
    }
    /// The alignment that a field has in `t`, which may be packed.
    pub fn at_most_packed(&mut self, t: Ty, align: V) -> V {
        let Some(n) = self.packed(t) else { return align };
        let n = self.word(n as u64);
        let less = self.cmp(Cmp::Ult, align, n);
        self.select(less, align, n)
    }
    pub fn packed(&mut self, t: Ty) -> Option<u32> {
        let Kind::Adt(d, _) = self.kind(t) else { return None };
        self.l.repr(d).packed
    }
    pub fn field_types(&mut self, t: Ty) -> Vec<Ty> {
        match self.kind(t) {
            Kind::Tuple(l) => self.l.c.t.get(l).to_vec(),
            Kind::Adt(d, args) => self.l.field_types(d, args),
            Kind::Closure(..) => self.l.captures(t).iter().map(|c| c.ty).collect(),
            _ => vec![],
        }
    }
    pub fn variant_field(&mut self, p: &Place, v: u32, k: u32) -> Place {
        let Kind::Adt(d, args) = self.kind(p.ty) else { return p.clone() };
        let variant = self.l.variants(d)[v as usize];
        let ty = self.l.field_types(variant, args)[k as usize];
        if let Some(q) = self.part_of_parts(p, in_variant(v, k), ty) {
            return q;
        }
        let at = self.layout(p.ty).variants[v as usize][k as usize];
        let mut path = p.path.clone();
        if let Some((_, s)) = &mut path {
            s.push(in_variant(v, k));
        }
        Place { addr: self.offset(p.addr, at), meta: None, ty, path }
    }
    fn step(&mut self, p: &Place, k: Step) -> Place {
        match k >> 16 {
            0 => self.field(p, k),
            v => self.variant_field(p, v - 1, k & 0xffff),
        }
    }
    /// What a `Box` points to.
    pub fn in_box(&mut self, p: &Place) -> Place {
        let to = self.l.pointee(p.ty);
        let q = self.box_pointer(p);
        let mut out = self.pointed(q, to);
        out.path = p.path.clone();
        if let Some((_, s)) = &mut out.path {
            s.push(IN_BOX);
        }
        out
    }
    /// The pointer is the first thing in a `Box`.
    pub fn box_pointer(&mut self, p: &Place) -> Val {
        let to = self.l.pointee(p.ty);
        let ptr = self.l.c.t.make(Kind::Ptr(true, to));
        let at = self.layout(p.ty).fields[0];
        let q = self.offset(p.addr, at);
        self.load_val(q, ptr)
    }

    // Places.

    /// The local and fields that an expression names.
    pub fn path(tree: &Tree, id: Id) -> Option<(u32, Vec<u32>)> {
        match &tree.exprs[id as usize].e {
            E::Local(l) => Some((*l, vec![])),
            E::Field(x, k) => {
                let (l, mut p) = Self::path(tree, *x)?;
                p.push(*k);
                Some((l, p))
            }
            _ => None,
        }
    }
    /// Where a captured value is.
    fn capture(&mut self, env: &Place, k: usize) -> Place {
        let mut p = self.field(env, k as u32);
        if let Some(f) = &self.poll
            && let Some(&Some(v)) = f.vars.get(k)
        {
            p.path = Some((v, vec![]));
        }
        p
    }
    fn captured(&mut self, id: Id) -> Option<Place> {
        let (l, path) = Self::path(&self.tree, id)?;
        if self.locals.contains_key(&l) {
            return None;
        }
        self.captured_part(l, &path)
    }
    /// Something of which a closure has some parts at most. Only its fields are looked at.
    fn in_parts(&mut self, local: u32, path: Vec<u32>, t: Ty) -> Place {
        // Not more than a pointer, as in `&(_, _)`, is ever read from it, and is not used then.
        let addr = self.alloca(16, 16);
        self.parts.insert(addr, (local, path));
        self.at_addr(addr, t)
    }
    fn part_of_parts(&mut self, p: &Place, k: Step, ty: Ty) -> Option<Place> {
        if self.parts.is_empty() {
            return None;
        }
        let (l, path) = self.parts.get(&p.addr)?;
        let (l, path) = (*l, [&path[..], &[k]].concat());
        Some(self.captured_part(l, &path).unwrap_or_else(|| self.in_parts(l, path, ty)))
    }
    fn captured_part(&mut self, l: u32, path: &[u32]) -> Option<Place> {
        let (n, env) = self.inside.clone()?;
        let all = self.l.captures_of(n);
        let k = all.list.iter().position(|c| c.local == l && c.path == path)?;
        let p = self.capture(&env, k);
        Some(match all.list[k].how {
            How::Ref(_) => {
                let to = self.l.pointee(p.ty);
                let v = self.load_val(p.addr, p.ty);
                self.pointed(v, to)
            }
            How::Value | How::Pointer => p,
        })
    }
    pub fn is_place(&self, id: Id) -> bool {
        matches!(self.tree.exprs[id as usize].e, E::Local(_) | E::Static(_) | E::Field(..) | E::Index(..) | E::OverIndex(..) | E::Deref(_) | E::OverDeref(_))
    }
    /// Where the value of an expression is; one that has no place gets a temporary one.
    pub fn place(&mut self, id: Id) -> Place {
        self.place_for(id, false)
    }
    /// The same, for something that may be changed there.
    pub fn place_for(&mut self, id: Id, change: bool) -> Place {
        let around = self.start(id);
        let p = self.place_inner(id, change);
        self.here = around;
        p
    }
    /// The place that patterns look at. A closure may have only those parts that they use.
    pub fn place_to_match(&mut self, id: Id, pats: &[Pid]) -> Place {
        if let Some((n, _)) = self.inside
            && let Some((l, path)) = F::path(&self.tree, id)
            && !self.locals.contains_key(&l)
            && !self.l.captures_of(n).list.iter().any(|c| c.local == l && path.starts_with(&c.path))
        {
            let t = self.ty(id);
            return self.in_parts(l, path, t);
        }
        let change = pats.iter().any(|&p| self.changes(p));
        self.place_for(id, change)
    }
    /// Notes that an expression is being made; gives what `here` was.
    fn start(&mut self, id: Id) -> Id {
        let around = self.here;
        if self.tree.exprs[id as usize].e.may_panic() {
            self.here = id;
        }
        around
    }
    fn place_inner(&mut self, id: Id, change: bool) -> Place {
        let extend = self.extend.take();
        let tree = self.tree.clone();
        if let E::Local(_) | E::Field(..) = tree.exprs[id as usize].e
            && let Some(p) = self.captured(id)
        {
            return p;
        }
        match &tree.exprs[id as usize].e {
            E::Local(l) => match self.locals.get(l) {
                Some(p) => p.0.clone(),
                None => {
                    self.problem("a local that is not there");
                    let t = self.ty(id);
                    let p = self.temp(t);
                    self.at_addr(p, t)
                }
            },
            E::Static(d) => {
                let t = self.ty(id);
                let s = self.l.sym(Item::Static(*d));
                let addr = if self.l.attribute(*d, "thread_local").is_some() { self.emit(Op::TlsAddr(s), I::I64) } else { self.emit(Op::SymAddr(s), I::I64) };
                self.at_addr(addr, t)
            }
            E::Field(x, k) => {
                self.extend = extend;
                let p = self.place_for(*x, change);
                self.field(&p, *k)
            }
            E::Deref(x) => {
                let t = self.ty(*x);
                let v = match tree.exprs[*x as usize].e {
                    E::Ref(m, x) if extend.is_some() => {
                        self.extend = extend;
                        let p = self.place_for(x, m);
                        self.pointer(&p)
                    }
                    _ => {
                        self.extend = extend.filter(|_| self.is_place(*x));
                        self.look(*x)
                    }
                };
                let to = self.l.pointee(t);
                self.pointed(v, to)
            }
            E::OverDeref(x) => {
                let t = self.ty(*x);
                self.extend = extend;
                let p = self.place_for(*x, change);
                if self.l.is_box(t) {
                    return self.in_box(&p);
                }
                let l = &self.l.c.lang;
                let (tr, name) = if change { (l.deref_mut, "deref_mut") } else { (l.deref, "deref") };
                let f = self.l.method(tr, name);
                let out = self.ty(id);
                let args = self.l.c.t.list(&[t]);
                let this = self.pointer(&p);
                let r = self.l.c.t.make(Kind::Ref(change, out));
                let v = self.call_fn(f, args, vec![(this, ERROR)], r, None);
                self.pointed(v, out)
            }
            E::Index(x, i) => {
                self.extend = extend;
                let p = self.place_for(*x, change);
                let Val::One(i) = self.value(*i) else { return p };
                let (to, len) = match self.kind(p.ty) {
                    Kind::Array(t, n) => {
                        let Kind::Const(n) = self.kind(n) else { return p };
                        (t, self.word(n))
                    }
                    Kind::Slice(t) => (t, p.meta.unwrap()),
                    _ => return p,
                };
                let ok = self.cmp(Cmp::Ult, i, len);
                let (yes, no) = (self.new_block(), self.new_block());
                self.fork(ok, yes, no);
                self.at = no;
                let f = self.l.c.lang.panic_bounds_check;
                self.call_fn(f, EMPTY, vec![(Val::One(i), USIZE), (Val::One(len), USIZE)], NEVER, None);
                self.effect(Op::Unreachable);
                self.resume(yes);
                let addr = self.element(p.addr, i, to);
                self.at_addr(addr, to)
            }
            E::OverIndex(x, i) => {
                let t = self.ty(*x);
                self.extend = extend;
                let p = self.place_for(*x, change);
                let index = self.ty(*i);
                let v = self.value(*i);
                let l = &self.l.c.lang;
                let tr = if change { l.index_mut } else { l.index };
                let f = self.l.method(tr, if change { "index_mut" } else { "index" });
                let args = self.l.c.t.list(&[t, index]);
                let out = self.ty(id);
                let r = self.l.c.t.make(Kind::Ref(change, out));
                let this = self.pointer(&p);
                let v = self.call_fn(f, args, vec![(this, ERROR), (v, index)], r, None);
                self.pointed(v, out)
            }
            _ => {
                let t = self.ty(id);
                if !change && let Some(s) = self.promoted(id) {
                    let l = self.layout(t);
                    // As with rustc, what has no size has no place either.
                    let addr = if l.size == 0 { self.word(l.align as u64) } else { self.emit(Op::SymAddr(s), I::I64) };
                    return self.at_addr(addr, t);
                }
                let addr = self.temp(t);
                let var = self.variable(addr, t);
                if extend.is_some() {
                    self.kept(id, addr)
                } else {
                    self.into(id, addr)
                }
                if let Some(v) = var {
                    self.set_flags(v, &[], true);
                    let to = extend.unwrap_or(self.temps);
                    self.own(to, v);
                }
                Place { addr, meta: None, ty: t, path: var.map(|v| (v, vec![])) }
            }
        }
    }
    pub fn element(&mut self, p: V, i: V, t: Ty) -> V {
        let size = self.layout(t).size;
        let n = self.word(size);
        let at = self.bin(Bin::Mul, i, n);
        self.bin(Bin::Add, p, at)
    }
    /// The value of an expression, which stays where it is.
    pub fn look(&mut self, id: Id) -> Val {
        if self.is_place(id) {
            let p = self.place(id);
            return self.load_val(p.addr, p.ty);
        }
        self.value(id)
    }

    // Values.

    pub fn value(&mut self, id: Id) -> Val {
        self.expr(id, None)
    }
    /// The value of an expression that has a scope of its own.
    pub fn all_of(&mut self, id: Id, dst: Option<V>) -> Val {
        self.next_is_whole = true;
        self.expr(id, dst)
    }
    pub fn into(&mut self, id: Id, dst: V) {
        self.expr(id, Some(dst));
    }
    pub fn scalar(&mut self, id: Id) -> V {
        match self.value(id) {
            Val::One(v) => v,
            Val::Two(v, _) => v,
            _ => {
                self.problem("a value that is no scalar");
                self.word(0)
            }
        }
    }
    /// The value of an expression, in `dst` if given. What is moved out is gone from its place.
    pub fn expr(&mut self, id: Id, dst: Option<V>) -> Val {
        let whole = std::mem::take(&mut self.next_is_whole);
        let outer = std::mem::replace(&mut self.is_whole, whole);
        let t = self.ty(id);
        let l = self.layout(t);
        let to = match dst {
            None if l.abi == Abi::Memory => Some(self.alloca(l.size, l.align)),
            _ => dst,
        };
        let v = if self.is_place(id) {
            self.is_whole = false;
            let p = self.place(id);
            let v = self.load_val(p.addr, t);
            self.moved(&p);
            v
        } else {
            let around = self.start(id);
            let v = self.expr_inner(id, t, to);
            self.here = around;
            v
        };
        self.is_whole = outer;
        if let Some(to) = to {
            match v {
                Val::Mem(p) if p == to => {}
                _ => self.store_val(to, v, t),
            }
            return Val::Mem(to);
        }
        v
    }
    /// Runs code that gives a value in several places, in memory that is then read.
    /// A number as it is written, or an array of them.
    fn is_number(&self, id: Id) -> bool {
        match &self.tree.exprs[id as usize].e {
            E::Int(_) | E::Float(_) => true,
            E::Neg(x) => matches!(self.tree.exprs[*x as usize].e, E::Int(_) | E::Float(_)),
            E::Array(l) => l.iter().all(|&x| self.is_number(x)),
            _ => false,
        }
    }
    pub fn joined(&mut self, t: Ty, to: Option<V>, f: impl FnOnce(&mut Self, V)) -> Val {
        let p = match to {
            Some(p) => p,
            None => self.temp(t),
        };
        f(self, p);
        if to.is_some() { Val::Mem(p) } else { self.load_val(p, t) }
    }
    pub fn args_of(&mut self, list: &[Id]) -> Vec<(Val, Ty)> {
        let leaves = self.may_leave(list);
        let mut held = vec![];
        let mut all: Vec<(Val, Ty)> = vec![];
        for (k, &x) in list.iter().enumerate() {
            let (v, t) = (self.value(x), self.ty(x));
            if k + 1 < list.len() && (leaves || self.may_panic(x, list)) && self.l.needs_drop(t) {
                let addr = self.in_memory(v, t);
                held.push((k, addr, self.hold(addr, t)));
            }
            all.push((v, t));
        }
        for (k, addr, h) in held {
            self.release(h);
            all[k].0 = self.load_val(addr, all[k].1);
        }
        all
    }
    /// The part of an expression with the highest number: what was put around something later has
    /// the number that it had, as the coercion of a `panic!()` to the type of a field.
    fn last_part(&self, mut x: Id) -> Id {
        while let E::Never(y) | E::Coerce(y) | E::Deref(y) | E::OverDeref(y) | E::Ref(_, y) = self.tree.exprs[x as usize].e
            && y > x
        {
            x = y;
        }
        x
    }
    /// Whether one of these, which are parts of something, may leave before all of them are made.
    fn may_leave(&self, list: &[Id]) -> bool {
        let (Some(&from), Some(to)) = (list.iter().min(), list.iter().map(|&x| self.last_part(x)).max()) else { return false };
        // Parts of an expression come before it.
        self.tree.exprs[from as usize..=to as usize].iter().any(|e| matches!(e.e, E::Return(_) | E::Break(..) | E::Continue(_) | E::Try(..) | E::Await(_)))
    }
    /// Whether the memory for a result has something that is destroyed when those scopes are left:
    /// the `a` in `Pair(a, return b)`.
    fn clash(&self, p: V, depth: usize) -> bool {
        let base = self.known.base_of(p).0;
        self.scopes[depth..].iter().flatten().any(|&v| self.known.base_of(self.vars[v as usize].addr).0 == base)
    }
    /// Leaves the scopes from `depth` on with a value.
    fn leave_with(&mut self, x: Option<Id>, dst: Option<V>, depth: usize) {
        let Some(x) = x else { return self.leave(depth) };
        let Some(p) = dst else {
            self.value(x);
            return self.leave(depth);
        };
        if !self.clash(p, depth) {
            self.into(x, p);
            return self.leave(depth);
        }
        let t = self.ty(x);
        let q = self.temp(t);
        self.into(x, q);
        self.leave(depth);
        let v = self.load_val(q, t);
        self.store_val(p, v, t);
    }
    /// Whether one of those after `x` may panic, and `x` has to be destroyed then.
    fn may_panic(&mut self, x: Id, list: &[Id]) -> bool {
        if self.calm {
            return false;
        }
        // These are in order, and all that may panic are among them.
        let next = self.tree.at.partition_point(|p| p.0 <= x);
        let Some(&(next, ..)) = self.tree.at.get(next) else { return false };
        // The last ones mostly have the highest numbers.
        let t = self.ty(x);
        list.iter().rev().any(|&y| self.last_part(y) >= next) && self.l.needs_drop(t)
    }
    /// A value that is destroyed if the code around it is left before `release`.
    fn hold(&mut self, addr: V, t: Ty) -> Option<u32> {
        let v = self.variable(addr, t)?;
        self.set_flags(v, &[], true);
        if self.is_whole {
            self.own(self.temps, v);
        } else {
            // It is destroyed before the temporaries that were made for it and for what comes after it.
            self.scopes.push(vec![]);
            self.own(self.scopes.len() - 1, v);
        }
        Some(v)
    }
    fn release(&mut self, v: Option<u32>) {
        if let Some(v) = v {
            let base = self.known.base_of(self.vars[v as usize].addr).0;
            if let Some(p) = &mut self.poll {
                p.free.push(base);
            }
            self.set_flags(v, &[], false);
            // Only what leaves the code before this has to destroy it.
            let k = self.scopes.iter().rposition(|s| s.contains(&v)).expect("what is released was held");
            if k > self.temps && k > self.block {
                self.scopes.remove(k);
            } else {
                self.scopes[k].retain(|&x| x != v);
            }
        }
    }
    fn expr_inner(&mut self, id: Id, t: Ty, to: Option<V>) -> Val {
        let keep = self.keep.take();
        if self.is_dead() {
            return self.nothing(t, to);
        }
        let tree = self.tree.clone();
        match &tree.exprs[id as usize].e {
            E::Missing(what) => {
                let text = match self.tree.at.binary_search_by_key(&id, |p| p.0) {
                    Ok(k) => {
                        let (file, line, _) = self.l.c.r.s.place_of(self.tree.at[k].1, self.tree.at[k].2);
                        format!("not supported: {what} at {file}:{line}")
                    }
                    Err(_) => format!("not supported: {what}"),
                };
                self.problem(&text);
                self.trap();
                self.anything(t)
            }
            E::Int(n) => match (self.layout(t).abi, n.get()) {
                (Abi::One(i), n) if i.is_float() => {
                    let x = n as f64;
                    self.float(x, i)
                }
                (Abi::One(i), n) => Val::One(self.int(i, n as u64)),
                (Abi::Two(..), n) => {
                    let lo = self.word(n as u64);
                    Val::Two(lo, self.word((n >> 64) as u64))
                }
                _ => Val::None,
            },
            E::Float(s) => match self.layout(t).abi {
                Abi::One(I::F32) => Val::One(self.int(I::F32, s.parse::<f32>().unwrap_or(0.0).to_bits() as u64)),
                Abi::One(I::F64) => Val::One(self.int(I::F64, s.parse::<f64>().unwrap_or(0.0).to_bits())),
                _ => {
                    self.problem("a wide or narrow float");
                    self.anything(t)
                }
            },
            E::Str(s) => {
                let p = self.sym(Item::Bytes(s.clone()));
                Val::Two(p, self.word(s.len() as u64))
            }
            E::Bytes(s) => {
                let p = self.sym(Item::Bytes(s.clone()));
                let to = self.l.pointee(t);
                if let Kind::Slice(_) = self.kind(to) { Val::Two(p, self.word(s.len() as u64)) } else { Val::One(p) }
            }
            E::CStr(s) => {
                let p = self.sym(Item::Bytes(s.clone()));
                Val::Two(p, self.word(s.len() as u64))
            }
            E::Local(_) | E::Static(_) | E::Field(..) | E::Index(..) | E::OverIndex(..) | E::Deref(_) | E::OverDeref(_) => unreachable!(),
            E::Param(x) => {
                let x = self.mono(*x);
                let (n, high) = match self.kind(x) {
                    Kind::Const(n) => (n, 0),
                    Kind::Wide(lo, hi) => (lo, hi),
                    _ => {
                        self.problem("the value of a constant parameter");
                        return self.anything(t);
                    }
                };
                match self.layout(t).abi {
                    Abi::One(i) => Val::One(self.int(i, n)),
                    Abi::Two(..) => {
                        let lo = self.word(n);
                        Val::Two(lo, self.word(high))
                    }
                    _ => Val::None,
                }
            }
            E::Const(d, args) => {
                let args = self.mono_args(*args);
                self.constant(*d, args, t)
            }
            E::Ahead(x) => {
                let s = self.l.sym(Item::Promoted(tree.number, *x, self.args));
                self.l.make(s);
                self.data(s, t)
            }
            E::Fn => Val::None,
            E::Adt(d, fields, base) => self.construct(keep, *d, fields, *base, t, to),
            E::Tuple(list) => {
                let whole: Vec<(u32, Id)> = list.iter().enumerate().map(|(k, &x)| (k as u32, x)).collect();
                if whole.is_empty() {
                    return Val::None;
                }
                self.joined(t, to, |s, p| {
                    let p = s.at_addr(p, t);
                    let (leaves, mut held) = (s.may_leave(list), vec![]);
                    for (k, x) in whole {
                        let q = s.field(&p, k);
                        s.kept_in(keep, x, q.addr);
                        if leaves || s.may_panic(x, list) {
                            held.push(s.hold(q.addr, q.ty));
                        }
                    }
                    held.into_iter().for_each(|h| s.release(h));
                })
            }
            E::Array(list) => {
                let Kind::Array(one, _) = self.kind(t) else { return self.anything(t) };
                let size = self.layout(one).size;
                // A table of numbers is data that is copied, not a store for each of them.
                if list.len() >= TABLE
                    && !self.l.makes_data()
                    && size * list.len() as u64 > 64
                    && list.iter().all(|&x| self.is_number(x))
                    && let Some(data) = self.promoted(id)
                {
                    return self.joined(t, to, |s, p| {
                        let from = s.emit(Op::SymAddr(data), I::I64);
                        s.copy(p, from, size * list.len() as u64);
                    });
                }
                self.joined(t, to, |s, p| {
                    let (leaves, mut held) = (s.may_leave(list), vec![]);
                    for (k, &x) in list.iter().enumerate() {
                        let q = s.offset(p, k as u64 * size);
                        s.kept_in(keep, x, q);
                        if leaves || s.may_panic(x, list) {
                            held.push(s.hold(q, one));
                        }
                    }
                    held.into_iter().for_each(|h| s.release(h));
                })
            }
            E::Repeat(x) => {
                let Kind::Array(one, n) = self.kind(t) else { return self.anything(t) };
                let Kind::Const(n) = self.kind(n) else {
                    self.problem("the length of an array");
                    return self.anything(t);
                };
                if n == 0 {
                    // The value is destroyed at once, but a constant is not even made.
                    if !matches!(tree.exprs[*x as usize].e, E::Const(..)) {
                        self.statement(*x);
                    }
                    return self.anything(t);
                }
                let v = self.value(*x);
                self.joined(t, to, |s, p| s.fill(p, v, one, n))
            }
            E::Call(f, args) => {
                let ft = self.ty(*f);
                match self.kind(ft) {
                    Kind::FnDef(d, l) => {
                        if self.l.c.r.defs[d as usize].kind != K::Fn {
                            let fields: Vec<(u32, Id)> = args.iter().enumerate().map(|(k, &x)| (k as u32, x)).collect();
                            return self.construct(keep, d, &fields, None, t, to);
                        }
                        // A trait object that is called by value stays where it is.
                        if let Some(&x) = args.first()
                            && self.is_place(x)
                        {
                            let xt = self.ty(x);
                            if !self.layout(xt).sized {
                                let p = self.place(x);
                                self.moved(&p);
                                let mut vals = vec![(self.pointer(&p), xt)];
                                vals.extend(self.args_of(&args[1..]));
                                return self.call_fn(d, l, vals, t, to);
                            }
                        }
                        let vals = self.args_of(args);
                        self.call_fn(d, l, vals, t, to)
                    }
                    Kind::FnPtr(..) => {
                        let p = self.scalar(*f);
                        let vals = self.args_of(args);
                        let c = matches!(self.kind(ft), Kind::FnPtr(_, true, _));
                        self.call_value(Callee::Ptr(p), vals, t, to, c)
                    }
                    Kind::Closure(n, _) => {
                        let once = self.l.captures_of(n).once;
                        let this = if once { self.value(*f) } else { Val::One(self.place(*f).addr) };
                        let vals = self.args_of(args);
                        self.call_closure(this, ft, once, vals, t, to)
                    }
                    _ => {
                        let text = self.l.c.show(ft);
                        self.problem(&format!("a call of {text}"));
                        self.trap();
                        self.anything(t)
                    }
                }
            }
            E::CallTrait(tr, f, args) => self.call_trait(*tr, *f, args, t, to),
            E::Ref(m, x) => {
                let p = self.place_for(*x, *m);
                let v = self.pointer(&p);
                // `&*p` tells that `p` is not null.
                if let E::Deref(y) = tree.exprs[*x as usize].e
                    && let Val::One(p) | Val::Two(p, _) = v
                    && let t = self.ty(y)
                    && matches!(self.kind(t), Kind::Ptr(..))
                {
                    self.effect(Op::NonZero(p));
                }
                v
            }
            E::Raw(m, x) => {
                let p = self.place_for(*x, *m);
                self.pointer(&p)
            }
            E::Neg(x) => {
                let v = self.value(*x);
                // `-128i8` is one number.
                if matches!(tree.exprs[*x as usize].e, E::Int(_)) { self.neg(v, t) } else { self.negative(v, t) }
            }
            E::Not(x) => {
                let v = self.value(*x);
                self.not(v, t)
            }
            E::Bin(op, a, b) => {
                let ta = self.ty(*a);
                let x = self.value(*a);
                let y = self.value(*b);
                let tb = self.ty(*b);
                self.arithmetic(*op, x, y, ta, tb)
            }
            E::And(..) | E::Or(..) | E::Let(..) => {
                let p = self.alloca(1, 1);
                let (no, end) = (self.new_block(), self.new_block());
                self.scopes.push(vec![]);
                let depth = self.scopes.len() - 1;
                let old = (std::mem::replace(&mut self.temps, depth), std::mem::replace(&mut self.block, depth));
                self.condition(id, no);
                let one = self.int(I::I8, 1);
                self.store(p, one);
                self.leave(depth);
                self.br(end);
                self.at = no;
                self.leave(depth);
                self.scopes.pop();
                (self.temps, self.block) = old;
                let zero = self.int(I::I8, 0);
                self.store(p, zero);
                self.br(end);
                self.at = end;
                Val::One(self.load(p, I::I8))
            }
            E::Assign(a, b) => {
                let tb = self.ty(*b);
                let v = self.value(*b);
                let p = self.place_for(*a, true);
                let mut v = v;
                if self.l.needs_drop(p.ty) && !self.is_empty(&p) {
                    // Something else has to destroy the new value if this panics.
                    let held = (!self.calm).then(|| {
                        let q = self.in_memory(v, tb);
                        (q, self.hold(q, tb))
                    });
                    // Who owns the place destroys what is in it, so that must not be the old value.
                    if p.path.is_none()
                        && let Some((_, Some(h))) = held
                    {
                        self.vars[h as usize].back = Some(self.keep_word(p.addr));
                    }
                    if let Some((v, path)) = &p.path {
                        self.own_flag(!self.calm, *v, path, p.ty);
                    }
                    self.drop_part(&p);
                    if let Some((q, h)) = held {
                        self.release(h);
                        if !matches!(v, Val::Mem(_)) {
                            v = self.load_val(q, tb);
                        }
                    }
                }
                self.store_val(p.addr, v, tb);
                if let Some((v, path)) = &p.path {
                    self.set_flags(*v, path, true);
                }
                Val::None
            }
            E::AssignOp(op, a, b) => {
                let tb = self.ty(*b);
                let y = self.value(*b);
                let p = self.place_for(*a, true);
                let x = self.load_val(p.addr, p.ty);
                let v = self.arithmetic(*op, x, y, p.ty, tb);
                self.store_val(p.addr, v, p.ty);
                Val::None
            }
            E::Cast(x) => {
                let from = self.ty(*x);
                if let (Kind::Adt(..), Kind::Adt(..)) = (self.kind(from), self.kind(t)) {
                    let v = self.value(*x);
                    return self.coerce(v, from, t, to);
                }
                let v = if let Kind::Adt(d, _) = self.kind(from) {
                    // Another discriminant of the same enum may be made of this one.
                    if let E::Adt(v, fields, None) = &tree.exprs[*x as usize].e
                        && fields.is_empty()
                        && self.l.c.r.defs[*v as usize].kind == K::Variant
                    {
                        let v = self.l.discriminant_of(*v);
                        let kind = self.l.c.discriminant(d);
                        let v = self.known_discriminant(kind, v);
                        return self.cast(v, kind, t);
                    }
                    let p = self.place(*x);
                    let v = self.discriminant(&p);
                    let kind = self.l.c.discriminant(d);
                    return self.cast(v, kind, t);
                } else {
                    self.value(*x)
                };
                self.cast(v, from, t)
            }
            E::Coerce(x) => {
                let from = self.ty(*x);
                self.next_is_whole = self.is_whole;
                let v = self.value(*x);
                self.coerce(v, from, t, to)
            }
            E::Never(x) => {
                self.next_is_whole = self.is_whole;
                self.value(*x);
                self.stop();
                self.anything(t)
            }
            E::Block(stmts, end) => {
                let before = self.live();
                let old = self.block;
                self.scopes.push(vec![]);
                self.block = self.scopes.len() - 1;
                let depth = self.block;
                for s in stmts {
                    match s {
                        Stmt::Let(p, init, no) => self.let_(*p, *init, *no),
                        Stmt::Super(p, init) => {
                            self.block = keep.unwrap_or(self.temps);
                            self.let_(*p, *init, None);
                            self.block = depth;
                        }
                        Stmt::Expr(x) => self.statement(*x),
                    }
                }
                let v = match end {
                    Some(x) if keep.is_some() && to.is_some() => {
                        let to = to.unwrap();
                        if self.edition_of(id) >= 2024 {
                            self.scope(|s| {
                                s.next_is_whole = true;
                                s.kept_in(keep, *x, to);
                            });
                        } else {
                            self.kept_in(keep, *x, to);
                        }
                        Val::Mem(to)
                    }
                    Some(x) if self.edition_of(id) >= 2024 => self.scope(|s| s.all_of(*x, to)),
                    Some(x) => self.expr(*x, to),
                    None => Val::None,
                };
                self.end_scope(depth);
                self.block = old;
                if end.is_none() {
                    self.forget(before);
                }
                if let (None, false) = (end, t == UNIT) { self.anything(t) } else { v }
            }
            E::If(on, yes, no) => {
                let (other, end) = (self.new_block(), self.new_block());
                let let_ = self.has_let(*on);
                // What `if let` looks at lived to the end of the statement before 2024.
                let late = let_ && self.edition_of(id) < 2024;
                self.joined(t, to, |s, p| {
                    s.scopes.push(vec![]);
                    let depth = s.scopes.len() - 1;
                    let old = (s.temps, std::mem::replace(&mut s.block, depth));
                    if !late {
                        s.temps = depth;
                    }
                    s.condition(*on, other);
                    if !let_ {
                        s.leave(depth);
                    }
                    (s.temps, s.block) = old;
                    s.scope(|s| s.kept_in(keep, *yes, p));
                    if let_ {
                        s.leave(depth);
                    }
                    s.br(end);
                    s.resume(other);
                    s.leave(depth);
                    if let Some(no) = no {
                        s.scope(|s| s.kept_in(keep, *no, p));
                    }
                    s.scopes.pop();
                    s.br(end);
                    s.at = end;
                })
            }
            E::Match(on, arms) => self.joined(t, to, |s, p| s.match_(keep, *on, arms, p)),
            E::Loop(n, body) => {
                let (top, end) = (self.new_block(), self.new_block());
                self.joined(t, to, |s, p| {
                    s.br(top);
                    s.at = top;
                    let outer = s.begin_loop();
                    s.target(*n, end, Some(top), Some(p));
                    s.statement(*body);
                    s.targets.pop();
                    s.br(top);
                    s.end_loop(outer);
                    s.at = end;
                })
            }
            E::While(n, on, body) => {
                let (top, end, no) = (self.new_block(), self.new_block(), self.new_block());
                self.br(top);
                self.at = top;
                let outer = self.begin_loop();
                self.target(*n, end, Some(top), None);
                let let_ = self.has_let(*on);
                self.scopes.push(vec![]);
                let depth = self.scopes.len() - 1;
                let old = (std::mem::replace(&mut self.temps, depth), std::mem::replace(&mut self.block, depth));
                self.condition(*on, no);
                if !let_ {
                    self.leave(depth);
                }
                (self.temps, self.block) = old;
                self.statement(*body);
                if let_ {
                    self.leave(depth);
                }
                self.br(top);
                self.at = no;
                self.leave(depth);
                self.scopes.pop();
                self.br(end);
                self.targets.pop();
                self.end_loop(outer);
                self.at = end;
                Val::None
            }
            E::For(n, p, it, next, body) => {
                let next = self.mono(*next);
                let it_ty = self.ty(*it);
                self.scopes.push(vec![]);
                let depth = self.scopes.len() - 1;
                let old = std::mem::replace(&mut self.temps, depth);
                let iter = self.place(*it);
                self.temps = old;
                let _ = it_ty;
                let (top, end) = (self.new_block(), self.new_block());
                self.br(top);
                self.at = top;
                let outer = self.begin_loop();
                self.target(*n, end, Some(top), None);
                self.scopes.push(vec![]);
                let inner = self.scopes.len() - 1;
                let Kind::FnDef(f, l) = self.kind(next) else {
                    self.problem("the iterator of a loop");
                    self.trap();
                    self.targets.pop();
                    self.scopes.truncate(depth);
                    self.at = end;
                    return Val::None;
                };
                let item = self.l.result(f, l);
                let addr = self.temp(item);
                let this = Val::One(iter.addr);
                let v = self.call_fn(f, l, vec![(this, ERROR)], item, Some(addr));
                if !matches!(v, Val::Mem(_)) {
                    self.store_val(addr, v, item);
                }
                let var = self.variable(addr, item);
                if let Some(v) = var {
                    self.set_flags(v, &[], true);
                    self.own(inner, v);
                }
                let some = Place { addr, meta: None, ty: item, path: var.map(|v| (v, vec![])) };
                let (yes, no) = (self.new_block(), self.new_block());
                let is = self.is_variant(&some, 1);
                self.cond_br(is, yes, no);
                self.at = no;
                self.br(end);
                self.at = yes;
                let one = self.variant_field(&some, 1, 0);
                let old = std::mem::replace(&mut self.block, inner);
                self.bind_all(*p, &one);
                self.block = old;
                self.statement(*body);
                self.end_scope(inner);
                self.br(top);
                self.targets.pop();
                self.end_loop(outer);
                self.at = end;
                self.end_scope(depth);
                Val::None
            }
            E::Labeled(n, x) => {
                let end = self.new_block();
                self.joined(t, to, |s, p| {
                    s.target(*n, end, None, Some(p));
                    s.into(*x, p);
                    s.targets.pop();
                    s.br(end);
                    s.at = end;
                })
            }
            E::Break(n, x) => {
                let Some(k) = self.targets.iter().rposition(|t| t.id == *n) else {
                    self.problem("a `break` out of nothing");
                    self.trap();
                    return Val::None;
                };
                let (dst, out, depth) = (self.targets[k].dst, self.targets[k].out, self.targets[k].depth);
                self.leave_with(*x, dst, depth);
                self.br(out);
                self.at = self.new_block();
                Val::None
            }
            E::Continue(n) => {
                if let Some(k) = self.targets.iter().rposition(|t| t.id == *n) {
                    let (to, depth) = (self.targets[k].again.unwrap(), self.targets[k].depth);
                    self.leave(depth);
                    self.br(to);
                }
                self.at = self.new_block();
                Val::None
            }
            E::Return(x) => {
                let (out, slot) = self.ret.unwrap();
                self.leave_with(*x, slot, 0);
                self.br(out);
                self.at = self.new_block();
                Val::None
            }
            E::Try(x, branch, from, around) => {
                let (branch, from) = (self.mono(*branch), self.mono(*from));
                let (Kind::FnDef(bd, bl), Kind::FnDef(fd, fl)) = (self.kind(branch), self.kind(from)) else { return self.anything(t) };
                let xt = self.ty(*x);
                let v = self.value(*x);
                let flow = self.l.result(bd, bl);
                let addr = self.temp(flow);
                let r = self.call_fn(bd, bl, vec![(v, xt)], flow, Some(addr));
                if !matches!(r, Val::Mem(_)) {
                    self.store_val(addr, r, flow);
                }
                let p = self.at_addr(addr, flow);
                let (go, stop) = (self.new_block(), self.new_block());
                let is = self.is_variant(&p, 0);
                self.cond_br(is, go, stop);
                self.at = stop;
                let rest = self.variant_field(&p, 1, 0);
                let v = self.load_val(rest.addr, rest.ty);
                let out = self.l.result(fd, fl);
                let (dst, end, depth) = match around.and_then(|n| self.targets.iter().rposition(|t| t.id == n)) {
                    Some(k) => (self.targets[k].dst, self.targets[k].out, self.targets[k].depth),
                    None => (self.ret.unwrap().1, self.ret.unwrap().0, 0),
                };
                let clash = dst.filter(|&d| self.clash(d, depth));
                let r = self.call_fn(fd, fl, vec![(v, rest.ty)], out, if clash.is_some() { None } else { dst });
                if clash.is_some() {
                    self.leave(depth);
                }
                if let Some(d) = dst
                    && (clash.is_some() || !matches!(r, Val::Mem(_)))
                {
                    self.store_val(d, r, out);
                }
                if clash.is_none() {
                    self.leave(depth);
                }
                self.br(end);
                self.at = go;
                let one = self.variant_field(&p, 0, 0);
                self.load_val(one.addr, one.ty)
            }
            E::Closure(n) => self.closure(*n, t, to),
            E::Await(x) => self.wait(*x, t, to),
            E::Format(x) => self.format(&x.template, &x.args, &x.uses, t, to),
            E::OffsetOf(of, steps) => {
                let mut of = self.mono(*of);
                let mut at = 0;
                for &k in steps {
                    let l = self.layout(of);
                    if k >> 16 != 0 {
                        let (v, k) = ((k >> 16) - 1, k & 0xffff);
                        at += l.variants[v as usize][k as usize];
                        let Kind::Adt(d, args) = self.kind(of) else { break };
                        let v = self.l.variants(d)[v as usize];
                        of = self.l.field_types(v, args)[k as usize];
                    } else {
                        at += l.fields[k as usize];
                        of = self.field_types(of)[k as usize];
                    }
                }
                Val::One(self.word(at))
            }
            E::Asm(asm, ops) => {
                self.asm(asm, ops);
                Val::None
            }
            E::Panic(message) => {
                match message {
                    Some(m) => {
                        let mt = self.ty(*m);
                        let v = self.value(*m);
                        let text = matches!(self.kind(mt), Kind::Ref(..));
                        let f = if text { self.l.c.lang.panic } else { self.l.c.lang.panic_fmt };
                        self.call_fn(f, EMPTY, vec![(v, mt)], NEVER, None);
                    }
                    None => {
                        let s = b"explicit panic";
                        let p = self.sym(Item::Bytes(s[..].into()));
                        let n = self.word(s.len() as u64);
                        let f = self.l.c.lang.panic;
                        self.call_fn(f, EMPTY, vec![(Val::Two(p, n), ERROR)], NEVER, None);
                    }
                }
                self.stop();
                self.anything(t)
            }
        }
    }
    fn mono_args(&mut self, l: List) -> List {
        self.l.mono_list(l, self.args)
    }
    pub fn float(&mut self, x: f64, i: I) -> Val {
        let bits = if i == I::F32 { (x as f32).to_bits() as u64 } else { x.to_bits() };
        Val::One(self.int(i, bits))
    }
    /// The value of a constant.
    pub fn constant(&mut self, d: u32, args: List, t: Ty) -> Val {
        let s = self.l.const_sym(d, args);
        self.l.make(s);
        self.data(s, t)
    }
    /// Reads data that never changes.
    pub fn data(&mut self, s: Sym, t: Ty) -> Val {
        let known = |l: &Low, at: u64, i: I| {
            let d = l.data(s)?;
            if d.relocs.iter().any(|r| r.at < at + i.size() as u64 && at < r.at + 8) {
                return None;
            }
            let b = d.bytes.get(at as usize..(at + i.size() as u64) as usize)?;
            let mut x = [0; 8];
            x[..b.len()].copy_from_slice(b);
            Some(u64::from_le_bytes(x))
        };
        let one = |f: &mut Self, at: u64, i: I| match known(f.l, at, i) {
            Some(v) => f.int(i, v),
            None => {
                let Some(d) = f.l.data(s) else {
                    f.problem("a constant without a value");
                    return f.int(i, 0);
                };
                if let Some(r) = d.relocs.iter().find(|r| r.at == at)
                    && i == I::I64
                {
                    let (sym, add) = (r.sym, r.addend);
                    let p = f.emit(Op::SymAddr(sym), I::I64);
                    return f.offset(p, add as u64);
                }
                let p = f.emit(Op::SymAddr(s), I::I64);
                let p = f.offset(p, at);
                f.load(p, i)
            }
        };
        match self.layout(t).abi {
            Abi::None => Val::None,
            Abi::One(i) => Val::One(one(self, 0, i)),
            Abi::Two(a, b, at) => {
                let x = one(self, 0, a);
                Val::Two(x, one(self, at as u64, b))
            }
            Abi::Memory => Val::Mem(self.emit(Op::SymAddr(s), I::I64)),
        }
    }
    /// `[v; n]`.
    pub fn fill(&mut self, p: V, v: Val, t: Ty, n: u64) {
        let size = self.layout(t).size;
        if size == 0 || n == 0 {
            return;
        }
        if n <= 4 {
            for k in 0..n {
                let q = self.offset(p, k * size);
                self.store_val(q, v, t);
            }
            return;
        }
        let byte = match v {
            Val::One(x) if size == 1 => Some(x),
            Val::One(x) if matches!(self.f.inst(x).op, Op::Const(0)) => Some(self.int(I::I8, 0)),
            _ => None,
        };
        if let Some(byte) = byte {
            let len = self.word(size * n);
            return self.effect(Op::MemSet { dst: p, byte, len });
        }
        let n = self.word(n);
        self.repeat(n, |s, i| {
            let q = s.element(p, i, t);
            s.store_val(q, v, t);
        });
    }
    /// Runs code for 0, 1, .. n - 1.
    pub fn repeat(&mut self, n: V, f: impl FnOnce(&mut Self, V)) {
        let k = self.alloca(8, 8);
        let zero = self.word(0);
        self.store(k, zero);
        let (top, body, end) = (self.new_block(), self.new_block(), self.new_block());
        self.br(top);
        self.at = top;
        let outer = self.begin_loop();
        let i = self.load(k, I::I64);
        let more = self.cmp(Cmp::Ult, i, n);
        self.cond_br(more, body, end);
        self.at = body;
        f(self, i);
        let one = self.word(1);
        let next = self.bin(Bin::Add, i, one);
        self.store(k, next);
        self.br(top);
        self.end_loop(outer);
        self.at = end;
    }
    fn target(&mut self, id: u32, out: Block, again: Option<Block>, dst: Option<V>) {
        self.targets.push(Target_ { id, out, again, dst, depth: self.scopes.len() });
    }
    /// A struct or variant, from its fields.
    fn construct(&mut self, keep: Option<usize>, d: u32, fields: &[(u32, Id)], base: Option<Id>, t: Ty, to: Option<V>) -> Val {
        let variant = (self.l.c.r.defs[d as usize].kind == K::Variant).then_some(d);
        if fields.is_empty() && base.is_none() && self.layout(t).size == 0 {
            return Val::None;
        }
        self.joined(t, to, |s, p| {
            let p = s.at_addr(p, t);
            let v = variant.map(|v| s.l.variant_index(v));
            let ids: Vec<Id> = fields.iter().map(|f| f.1).chain(base).collect();
            let (leaves, mut held) = (s.may_leave(&ids), vec![]);
            for &(k, x) in fields {
                let q = if let Some(v) = v { s.variant_field(&p, v, k) } else { s.field(&p, k) };
                s.kept_in(keep, x, q.addr);
                if leaves || s.may_panic(x, &ids) {
                    held.push(s.hold(q.addr, q.ty));
                }
            }
            let from = base.map(|b| s.place(b));
            held.into_iter().for_each(|h| s.release(h));
            if let Some(from) = from {
                for k in 0..s.field_types(t).len() as u32 {
                    if !fields.iter().any(|f| f.0 == k) {
                        let (x, q) = (s.field(&from, k), s.field(&p, k));
                        let v = s.load_val(x.addr, x.ty);
                        s.store_val(q.addr, v, x.ty);
                        s.moved(&x);
                    }
                }
            }
            if let Some(v) = v {
                s.set_variant(&p, v);
            }
        })
    }
    fn closure(&mut self, n: u32, t: Ty, to: Option<V>) -> Val {
        let all = self.l.captures_of(n);
        let future = self.l.future_of(t).is_some();
        if all.list.is_empty() && !future {
            return Val::None;
        }
        self.joined(t, to, |s, p| {
            let env = s.at_addr(p, t);
            if future {
                s.set_state(p, t, 0);
            }
            for (k, c) in all.list.iter().enumerate() {
                let q = s.field(&env, k as u32);
                let mut from = s.outer(c.local, &c.path);
                match c.how {
                    How::Ref(_) => {
                        let v = s.pointer(&from);
                        s.store_val(q.addr, v, q.ty);
                    }
                    How::Value | How::Pointer => {
                        from.ty = q.ty;
                        let v = s.load_val(from.addr, from.ty);
                        s.store_val(q.addr, v, q.ty);
                        if c.how == How::Value {
                            s.moved(&from);
                        }
                    }
                }
            }
        })
    }
    /// A part of a local of the function, or of a closure's captures.
    fn outer(&mut self, local: u32, path: &[u32]) -> Place {
        if let Some((p, _)) = self.locals.get(&local) {
            let mut p = p.clone();
            for &k in path {
                p = self.step(&p, k);
            }
            return p;
        }
        if let Some((n, env)) = self.inside.clone() {
            let all = self.l.captures_of(n);
            let found = all.list.iter().position(|c| c.local == local && path.starts_with(&c.path));
            if let Some(k) = found {
                let mut p = self.capture(&env, k);
                if let How::Ref(_) = all.list[k].how {
                    let to = self.l.pointee(p.ty);
                    let v = self.load_val(p.addr, p.ty);
                    p = self.pointed(v, to);
                }
                for &x in &path[all.list[k].path.len()..] {
                    p = self.step(&p, x);
                }
                return p;
            }
        }
        self.problem("a captured local that is not there");
        let p = self.alloca(64, 16);
        self.at_addr(p, ERROR)
    }

    // Statements and conditions.

    /// Runs code whose temporaries end with it.
    pub fn scope<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(vec![]);
        let depth = self.scopes.len() - 1;
        let old = std::mem::replace(&mut self.temps, depth);
        let r = f(self);
        self.temps = old;
        self.end_scope(depth);
        r
    }
    /// An expression whose value nobody needs.
    fn statement(&mut self, id: Id) {
        let before = self.live();
        self.scope(|s| {
            let t = s.ty(id);
            if s.is_place(id) && !s.l.needs_drop(t) {
                s.place(id);
                return;
            }
            let v = s.value(id);
            if s.l.needs_drop(t) {
                let p = s.in_memory(v, t);
                let p = s.at_addr(p, t);
                s.destroy(&p);
            }
        });
        self.forget(before);
    }
    fn let_(&mut self, p: Pid, init: Option<Id>, no: Option<Id>) {
        let Some(init) = init else {
            self.declare(p);
            return;
        };
        // A value goes directly to a name for all of it.
        if let (ftl_types::tree::P::Bind(l, By::Value, None), None) = (&self.tree.pats[p as usize].p, no) {
            let l = *l;
            let pt = self.tree.pats[p as usize].ty;
            let t = self.mono(pt);
            if self.layout(t).sized {
                let addr = self.temp(t);
                self.scope(|s| {
                    s.kept(init, addr);
                    // Before the temporaries go, which may panic.
                    s.new_local(l, addr, t, true);
                });
                return;
            }
        }
        let fail = self.new_block();
        // What comes after these in the block lives as long as the names.
        let (block, known) = (self.block, self.scopes[self.block].len());
        self.scope(|s| {
            let place = if s.is_place(init) {
                s.extend = s.refers(p).then_some(s.block);
                s.place_to_match(init, &[p])
            } else {
                let t = s.ty(init);
                let addr = s.temp(t);
                s.kept(init, addr);
                let var = s.variable(addr, t);
                if let Some(v) = var {
                    s.set_flags(v, &[], true);
                    // References into it stay valid.
                    let to = if s.refers(p) { s.block } else { s.temps };
                    s.own(to, v);
                }
                Place { addr, meta: None, ty: t, path: var.map(|v| (v, vec![])) }
            };
            if no.is_none() {
                s.test(p, &place, fail);
                s.bind_all(p, &place);
                return;
            }
            // What the value needed is gone before `else`.
            let not = s.new_block();
            s.test(p, &place, not);
            s.bind_all(p, &place);
            let yes = s.at;
            s.at = not;
            let depth = s.scopes.len() - 1;
            s.leave(depth);
            s.leave_newer(block, known);
            s.br(fail);
            s.at = yes;
        });
        let next = self.new_block();
        self.br(next);
        self.at = fail;
        if let Some(no) = no {
            self.value(no);
        }
        self.stop();
        self.at = next;
    }
    /// The value of a `let`: temporaries that it refers to live as long as the variable.
    fn kept(&mut self, id: Id, dst: V) {
        let whole = std::mem::take(&mut self.next_is_whole);
        let outer = std::mem::replace(&mut self.is_whole, whole);
        self.kept_inner(id, dst);
        self.is_whole = outer;
    }
    fn kept_inner(&mut self, id: Id, dst: V) {
        let tree = self.tree.clone();
        let t = self.ty(id);
        match &tree.exprs[id as usize].e {
            E::Ref(m, x) | E::Raw(m, x) => {
                self.extend = Some(self.block);
                let p = self.place_for(*x, *m);
                self.extend = None;
                let v = self.pointer(&p);
                self.store_val(dst, v, t);
            }
            E::Coerce(x) | E::Cast(x) if self.extends(*x) => {
                let from = self.ty(*x);
                let p = self.temp(from);
                self.kept(*x, p);
                let v = self.load_val(p, from);
                let coerces = matches!(tree.exprs[id as usize].e, E::Coerce(_));
                let v = if coerces { self.coerce(v, from, t, Some(dst)) } else { self.cast(v, from, t) };
                if !matches!(v, Val::Mem(_)) {
                    self.store_val(dst, v, t);
                }
            }
            E::Format(..) => {
                self.extend = Some(self.block);
                self.into(id, dst);
                self.extend = None;
            }
            E::Tuple(list) if !list.is_empty() => {
                let p = self.at_addr(dst, t);
                let mut held = vec![];
                for (k, &x) in list.iter().enumerate() {
                    let q = self.field(&p, k as u32);
                    self.kept(x, q.addr);
                    if self.may_leave(list) || self.may_panic(x, list) {
                        held.push(self.hold(q.addr, q.ty));
                    }
                }
                held.into_iter().for_each(|h| self.release(h));
            }
            E::Adt(d, fields, None) if self.l.c.r.defs[*d as usize].kind != K::Variant => {
                let p = self.at_addr(dst, t);
                let ids: Vec<Id> = fields.iter().map(|f| f.1).collect();
                let mut held = vec![];
                for &(k, x) in fields {
                    let q = self.field(&p, k);
                    self.kept(x, q.addr);
                    if self.may_leave(&ids) || self.may_panic(x, &ids) {
                        held.push(self.hold(q.addr, q.ty));
                    }
                }
                held.into_iter().for_each(|h| self.release(h));
            }
            E::Array(_) | E::Block(..) | E::If(..) | E::Match(..) | E::Adt(..) | E::Call(..) => {
                self.keep = Some(self.block);
                self.next_is_whole = self.is_whole;
                self.into(id, dst);
                self.keep = None;
            }
            _ => {
                self.next_is_whole = self.is_whole;
                self.into(id, dst);
            }
        }
    }
    /// A part of the value of a `let`, if `keep` is set.
    /// The edition of a block or `if`.
    fn edition_of(&self, id: Id) -> u32 {
        let l = &self.tree.editions;
        l.iter().find(|e| e.0 == id).map_or(self.edition, |e| e.1)
    }
    pub fn kept_in(&mut self, keep: Option<usize>, id: Id, dst: V) {
        let Some(scope) = keep else { return self.into(id, dst) };
        let old = std::mem::replace(&mut self.block, scope);
        self.kept(id, dst);
        self.block = old;
    }
    /// Whether an expression with a pointer to a temporary may be the value of this one.
    fn extends(&self, id: Id) -> bool {
        match self.tree.exprs[id as usize].e {
            E::Ref(..) | E::Raw(..) | E::Block(..) | E::If(..) | E::Match(..) => !self.is_place(id),
            E::Coerce(x) | E::Cast(x) => self.extends(x),
            _ => false,
        }
    }
    pub fn has_let(&self, id: Id) -> bool {
        match self.tree.exprs[id as usize].e {
            E::Let(..) => true,
            E::And(a, b) => self.has_let(a) || self.has_let(b),
            _ => false,
        }
    }
    /// Goes to `no` if a condition is false; names in its patterns are bound.
    pub fn condition(&mut self, id: Id, no: Block) {
        let tree = self.tree.clone();
        match &tree.exprs[id as usize].e {
            E::And(a, b) => {
                self.condition(*a, no);
                self.condition(*b, no);
            }
            E::Or(a, b) => {
                let (second, yes) = (self.new_block(), self.new_block());
                self.condition(*a, second);
                self.br(yes);
                self.at = second;
                self.condition(*b, no);
                self.br(yes);
                self.at = yes;
            }
            E::Not(a) if self.ty(id) == BOOL && !self.has_let(*a) => {
                let yes = self.new_block();
                self.condition(*a, yes);
                self.br(no);
                self.at = yes;
            }
            E::Let(p, x) => {
                let place = self.place_to_match(*x, &[*p]);
                self.test(*p, &place, no);
                self.bind_all(*p, &place);
            }
            _ => {
                // Each side of `&&` and `||` destroys its temporaries before the next one runs.
                let v = self.scope(|s| {
                    s.next_is_whole = true;
                    s.scalar(id)
                });
                let yes = self.new_block();
                self.cond_br(v, yes, no);
                self.enter(yes);
            }
        }
    }

    // Calls.

    fn call_trait(&mut self, tr: u32, f: Id, args: &[Id], t: Ty, to: Option<V>) -> Val {
        let ft = self.ty(f);
        let lang = &self.l.c.lang;
        let once = tr == lang.fn_once || tr == lang.async_fn_once;
        let changes = tr == lang.call_mut || tr == lang.async_fn_mut;
        let name = match tr {
            _ if tr == lang.async_fn => "async_call",
            _ if tr == lang.async_fn_mut => "async_call_mut",
            _ if tr == lang.async_fn_once => "async_call_once",
            _ if once => "call_once",
            _ if changes => "call_mut",
            _ => "call",
        };
        let method = self.l.method(tr, name);
        if let Kind::FnDef(d, l) = self.kind(ft) {
            let vals = self.args_of(args);
            return self.call_fn(d, l, vals, t, to);
        }
        if let Kind::FnPtr(..) = self.kind(ft) {
            let p = self.scalar(f);
            let vals = self.args_of(args);
            let c = matches!(self.kind(ft), Kind::FnPtr(_, true, _));
            return self.call_value(Callee::Ptr(p), vals, t, to, c);
        }
        let sized = self.layout(ft).sized;
        let this = if once && sized {
            (self.value(f), ft)
        } else {
            let p = self.place_for(f, changes);
            if once {
                self.moved(&p);
            }
            (self.pointer(&p), if once { ft } else { ERROR })
        };
        let vals = self.args_of(args);
        if let Kind::Closure(..) = self.kind(ft) {
            return self.call_closure(this.0, ft, once, vals, t, to);
        }
        // Everything else takes the arguments as a tuple.
        let types: Vec<Ty> = vals.iter().map(|v| v.1).collect();
        let tuple = self.l.c.t.tuple(&types);
        let v = self.tuple(vals, tuple);
        let l = self.l.c.t.list(&[ft, tuple]);
        self.call_fn(method, l, vec![this, (v, tuple)], t, to)
    }
    pub fn tuple(&mut self, vals: Vec<(Val, Ty)>, tuple: Ty) -> Val {
        let p = self.temp(tuple);
        let p = self.at_addr(p, tuple);
        for (k, (v, t)) in vals.into_iter().enumerate() {
            let q = self.field(&p, k as u32);
            self.store_val(q.addr, v, t);
        }
        self.load_val(p.addr, tuple)
    }
    pub fn untuple(&mut self, v: Val, tuple: Ty) -> Vec<(Val, Ty)> {
        let p = self.in_memory(v, tuple);
        let p = self.at_addr(p, tuple);
        (0..self.field_types(tuple).len() as u32)
            .map(|k| {
                let q = self.field(&p, k);
                (self.load_val(q.addr, q.ty), q.ty)
            })
            .collect()
    }
    /// `this` is a pointer, or the closure itself if it is called once.
    pub fn call_closure(&mut self, this: Val, ft: Ty, once: bool, mut vals: Vec<(Val, Ty)>, t: Ty, to: Option<V>) -> Val {
        let Kind::Closure(n, _) = self.kind(ft) else { unreachable!() };
        let p = if once {
            self.in_memory(this, ft)
        } else if let Val::One(p) = this {
            p
        } else {
            self.word(0)
        };
        if let Some(k) = self.l.c.closures.get(n as usize + 1)
            && k.future == Future::Closure(n)
        {
            return self.future_of_closure(p, ft, once, vals, t, to);
        }
        vals.insert(0, (Val::One(p), USIZE));
        let s = self.l.sym(Item::Closure(ft));
        // One that keeps its captures leaves them to whoever has it.
        let ours = once && !self.l.captures_of(n).once;
        let held = if ours { self.hold(p, ft) } else { None };
        let v = self.call_value(Callee::Sym(s), vals, t, to, false);
        if ours {
            self.release(held);
            let p = self.at_addr(p, ft);
            self.destroy(&p);
        }
        v
    }
    /// Calls a function, or what a trait's function means for these types.
    pub fn call_fn(&mut self, d: u32, args: List, vals: Vec<(Val, Ty)>, t: Ty, to: Option<V>) -> Val {
        if self.poll.is_none() || self.nested > 0 {
            return self.call_target(d, args, vals, t, to);
        }
        let given: Vec<V> = vals.iter().filter_map(|v| if let Val::Mem(p) = v.0 { Some(p) } else { None }).collect();
        let before = self.live();
        let v = self.call_target(d, args, vals, t, to);
        self.forget_but(before, v);
        self.taken(&given);
        v
    }
    fn call_target(&mut self, d: u32, args: List, mut vals: Vec<(Val, Ty)>, t: Ty, to: Option<V>) -> Val {
        if self.is_dead() {
            return self.nothing(t, to);
        }
        match self.l.target(d, args) {
            Target::Fn(d, l) if self.l.is_async(d) => {
                let t = self.l.result(d, l);
                self.new_future(t, vals, to)
            }
            Target::Poll(x) => {
                let s = self.l.sym(Item::Poll(x));
                self.call_value(Callee::Sym(s), vals, t, to, false)
            }
            Target::Fn(d, l) => {
                // What this program itself defines is called without the rules of C.
                let declared = d;
                let d = self.l.defined(d).unwrap_or(d);
                let foreign = self.l.is_foreign(d);
                if foreign {
                    let name = self.l.attribute(d, "link_name").unwrap_or_default();
                    if name.starts_with("llvm.") {
                        return self.llvm(&name, &vals, t, to);
                    }
                    if self.l.name_of(d) == "__rust_no_alloc_shim_is_unstable_v2" {
                        return Val::None;
                    }
                }
                // `#[alloc_error_handler]` takes the size and the alignment as a `Layout`.
                if d != declared
                    && self.l.name_of(declared) == "__rust_alloc_error_handler"
                    && let [layout] = self.l.params(d, l)[..]
                {
                    let (p, at) = (self.temp(layout), self.layout(layout).fields.clone());
                    for (v, at) in vals.iter().zip(at) {
                        let (Val::One(v), q) = (v.0, self.offset(p, at)) else { continue };
                        self.store(q, v);
                    }
                    vals = vec![(self.load_val(p, layout), layout)];
                }
                if self.l.takes_list(d) {
                    let s = self.l.sym(Item::ForC(d, l));
                    return self.call_value(Callee::Sym(s), vals, t, to, true);
                }
                if !foreign && self.l.is_tracked(d) {
                    let place = self.place_of_call();
                    if self.fits_here(d) {
                        return self.in_place(d, l, vals, to, Some(place));
                    }
                    vals.insert(0, (Val::One(place), USIZE));
                    let s = self.l.sym(Item::Tracked(d, l));
                    return self.call_value(Callee::Sym(s), vals, t, to, false);
                }
                if !foreign && self.fits_here(d) {
                    return self.in_place(d, l, vals, to, None);
                }
                let s = self.l.sym(Item::Fn(d, l));
                let c = foreign && self.l.c.follows_c(d);
                self.call_value(Callee::Sym(s), vals, t, to, c)
            }
            Target::Constructor(d, l) => {
                let s = self.l.sym(Item::Constructor(d, l));
                self.call_value(Callee::Sym(s), vals, t, to, false)
            }
            Target::Clone(x) => {
                let s = self.l.sym(Item::Clone(x));
                self.call_value(Callee::Sym(s), vals, t, to, false)
            }
            Target::Intrinsic(d, l) => self.intrinsic(d, l, vals, t, to),
            Target::Virtual(d, l) => {
                let this = self.l.c.t.at(l, 0);
                let Some(slot) = self.l.slot(this, d) else {
                    self.problem("a method that is not in the table");
                    self.trap();
                    return self.anything(t);
                };
                let Val::Two(p, table) = vals[0].0 else {
                    self.problem("a trait object that is no wide pointer");
                    self.trap();
                    return self.anything(t);
                };
                vals[0] = (Val::One(p), USIZE);
                let q = self.offset(table, slot as u64 * 8);
                let f = self.load(q, I::I64);
                if self.l.is_tracked(d) && !matches!(self.l.c.sig(d).params.first().map(|&p| self.l.c.t.kind(p)), Some(Kind::Param(0, _))) {
                    let place = self.place_of_call();
                    vals.insert(0, (Val::One(place), USIZE));
                }
                self.call_value(Callee::Ptr(f), vals, t, to, false)
            }
            Target::Call(m, ft) => {
                let once = [self.l.c.lang.fn_once, self.l.c.lang.async_fn_once].contains(&self.l.c.around(m));
                let this = vals.remove(0);
                let (v, tuple) = vals.remove(0);
                let vals = self.untuple(v, tuple);
                match self.kind(ft) {
                    Kind::Closure(..) => self.call_closure(this.0, ft, once, vals, t, to),
                    Kind::FnDef(d, l) => self.call_fn(d, l, vals, t, to),
                    _ => {
                        let Val::One(mut f) = this.0 else { return self.anything(t) };
                        if !once {
                            f = self.load(f, I::I64);
                        }
                        self.call_value(Callee::Ptr(f), vals, t, to, false)
                    }
                }
            }
        }
    }
    /// The call itself. The type of an argument that is a pointer anyway can be left out.
    pub fn call_value(&mut self, callee: Callee, vals: Vec<(Val, Ty)>, t: Ty, to: Option<V>, foreign: bool) -> Val {
        if foreign {
            return self.call_foreign(callee, vals, t, to);
        }
        let mut sig = Sig::default();
        let mut args = vec![];
        let ret = self.layout(t);
        let mut out = None;
        match ret.abi {
            Abi::None => {}
            Abi::One(i) => sig.rets.push(i),
            Abi::Two(a, b, _) => sig.rets.extend([a, b]),
            Abi::Memory => {
                let p = match to {
                    Some(p) => p,
                    None => self.temp(t),
                };
                sig.params.push(Param::Val(I::I64));
                args.push(p);
                out = Some(p);
            }
        }
        for (v, _) in vals {
            match v {
                Val::None => {}
                Val::One(x) => args.push(x),
                Val::Two(x, y) => args.extend([x, y]),
                Val::Mem(p) => args.push(p),
            }
        }
        for &a in &args[sig.params.len()..] {
            sig.params.push(Param::Val(self.f.ty(a)));
        }
        let two = sig.rets.get(1).copied();
        let first = sig.rets.first().copied();
        let op = Op::Call { callee, sig: Box::new(sig), args: args.into(), pad: !self.calm as u32 };
        self.note(&op);
        let r = self.f.push(self.at, op, first);
        if ret.never {
            self.stop();
            return self.anything(t);
        }
        match (out, first, two) {
            (Some(p), ..) => Val::Mem(p),
            (_, Some(_), Some(b)) => Val::Two(r, self.emit(Op::Hi(r), b)),
            (_, Some(_), None) => Val::One(r),
            _ => Val::None,
        }
    }

    // The function itself.

    /// Takes the parameters, runs the body, and returns.
    pub fn body(&mut self, params: &[(Pid, Ty)], ret: Ty, root: Id, mut next: u32) {
        let l = self.layout(ret);
        let mut slot = None;
        if l.abi == Abi::Memory {
            slot = Some(self.param(0));
            next = next.max(1);
        } else if l.abi != Abi::None {
            slot = Some(self.alloca(l.size, l.align));
        }
        let out = self.new_block();
        self.ret = Some((out, slot));
        let mut places = vec![];
        for &(p, t) in params {
            let t = self.mono(t);
            let addr = self.take(t, &mut next);
            let var = self.variable(addr, t);
            if let Some(v) = var {
                self.set_flags(v, &[], true);
                self.own(0, v);
            }
            places.push((p, Place { addr, meta: None, ty: t, path: var.map(|v| (v, vec![])) }));
        }
        places.into_iter().for_each(|(p, place)| self.bind_param(0, p, place));
        self.scope(|s| match slot {
            Some(p) => _ = s.all_of(root, Some(p)),
            None => {
                s.value(root);
            }
        });
        self.leave(0);
        if self.is_reached(out) {
            self.br(out);
            self.at = out;
        }
        let vals = match (l.abi, slot) {
            (Abi::One(_) | Abi::Two(..), Some(p)) => match self.load_val(p, ret) {
                Val::One(x) => vec![x],
                Val::Two(x, y) => vec![x, y],
                _ => vec![],
            },
            _ => vec![],
        };
        self.effect(Op::Ret(vals.into()));
    }
    pub fn param(&mut self, k: u32) -> V {
        let ty = self.f.sig.params[k as usize].ty();
        self.f.push(Block(0), Op::Param(k), Some(ty))
    }
    /// The next parameter in memory.
    pub fn take(&mut self, t: Ty, next: &mut u32) -> V {
        let v = self.take_val(t, next);
        match v {
            Val::Mem(p) => p,
            Val::None => self.alloca(0, self.l.layouts[&t].align),
            _ => {
                let p = self.temp(t);
                self.store_val(p, v, t);
                p
            }
        }
    }
    pub fn take_val(&mut self, t: Ty, next: &mut u32) -> Val {
        let mut one = |s: &mut Self| {
            *next += 1;
            s.param(*next - 1)
        };
        match self.layout(t).abi {
            Abi::None => Val::None,
            Abi::One(_) => Val::One(one(self)),
            Abi::Two(..) => {
                let x = one(self);
                Val::Two(x, one(self))
            }
            Abi::Memory => Val::Mem(one(self)),
        }
    }
}
