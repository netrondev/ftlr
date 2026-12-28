//! What closures take from around them.

use std::collections::HashSet;
use std::rc::Rc;

use ftl_syntax::Kind as K;
use ftl_types::tree::{By, E, Future, Id, P, Pid, Stmt, Tree};
use ftl_types::ty::*;

use crate::Low;
use crate::body::{F, in_variant};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum How {
    /// A copy of a pointer, as only what it points to is used.
    Pointer,
    Ref(bool),
    Value,
}

impl How {
    /// What two uses of the same place, or of it and something inside, need together. What is behind
    /// a pointer inside of something needs no more than a look at that.
    fn with(self, other: How) -> How {
        match (self, other) {
            (How::Pointer, How::Pointer) => How::Pointer,
            (How::Pointer, x) | (x, How::Pointer) => x.max(How::Ref(false)),
            (a, b) => a.max(b),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Capture {
    pub local: u32,
    /// The fields that lead from the local to the part that is captured.
    pub path: Vec<u32>,
    pub how: How,
    /// The type of the closure's field.
    pub ty: Ty,
}
#[derive(Default)]
pub struct Captures {
    pub list: Vec<Capture>,
    /// Whether a call uses up something that was captured.
    pub once: bool,
    /// Whether a call changes something that was captured.
    pub changes: bool,
}

struct Walk<'x, 'a> {
    l: &'x mut Low<'a>,
    tree: Rc<Tree>,
    out: Captures,
    /// Locals of the closure itself.
    own: HashSet<u32>,
    is_move: bool,
    edition: u32,
}

impl Low<'_> {
    /// The captures of a closure, in terms of the parameters of the item that it is in.
    pub fn captures_of(&mut self, n: u32) -> Rc<Captures> {
        if let Some(c) = self.captured.get(&n) {
            return c.clone();
        }
        let k = &self.c.closures[n as usize];
        let (owner, number, body, pats, is_move, edition, future) = (k.owner, k.tree, k.body, k.pats.clone(), k.is_move, k.edition, k.future);
        let tree = self.c.tree(number);
        if matches!(future, Future::Fn | Future::Closure(_)) {
            // The parameters, and for a closure itself or where it is.
            let mut all: Vec<Ty> = tree.params.iter().map(|p| p.1).collect();
            if let Future::Closure(of) = future {
                let params = self.c.closures[of as usize].params;
                let own = self.c.identity(owner);
                all = self.c.t.get(params).to_vec();
                all.extend([self.c.t.make(Kind::Closure(of, own)), USIZE]);
            }
            let list = all.into_iter().map(|ty| Capture { local: u32::MAX, path: vec![], how: How::Value, ty }).collect();
            let out = Rc::new(Captures { list, once: true, changes: false });
            self.captured.insert(n, out.clone());
            return out;
        }
        let b = self.c.bounds(owner);
        let env = Rc::new(self.c.elaborate(&b));
        let old = std::mem::replace(&mut self.c.i.env, env);
        let mut w = Walk { l: self, tree, out: Captures::default(), own: HashSet::new(), is_move, edition };
        for p in pats {
            w.pattern(p);
        }
        w.value(body);
        let own = std::mem::take(&mut w.own);
        w.out.list.retain(|c| !own.contains(&c.local));
        if edition < 2021 {
            w.whole();
        }
        // The parts of a variable are destroyed in the order of its fields.
        let mut locals: Vec<u32> = vec![];
        for c in &w.out.list {
            if !locals.contains(&c.local) {
                locals.push(c.local);
            }
        }
        if locals.len() < w.out.list.len() {
            w.out.list.sort_by_cached_key(|c| (locals.iter().position(|&l| l == c.local), c.path.clone()));
        }
        let mut out = w.out;
        self.c.i.env = old;
        for c in &mut out.list {
            if let How::Ref(m) = c.how {
                c.ty = self.c.t.make(Kind::Ref(m, c.ty));
            }
        }
        let out = Rc::new(out);
        self.captured.insert(n, out.clone());
        out
    }
    /// The captures of a closure's type.
    pub fn captures(&mut self, t: Ty) -> Vec<Capture> {
        let Kind::Closure(n, l) = self.c.t.kind(t) else { return vec![] };
        let all = self.captures_of(n);
        let mut all: Vec<Capture> = all.list.iter().map(|c| Capture { ty: self.mono(c.ty, l), ..c.clone() }).collect();
        for c in &mut all {
            c.ty = self.kept_type(c);
        }
        all
    }
    pub fn kept_type(&mut self, c: &Capture) -> Ty {
        match self.c.t.kind(c.ty) {
            // `|k| self.n + k` with `self: &mut T` borrows `self.n`, and can be cloned.
            Kind::Ref(true, x) if c.how == How::Pointer => self.c.t.make(Kind::Ref(false, x)),
            _ => c.ty,
        }
    }
}

impl Walk<'_, '_> {
    fn ty(&self, id: Id) -> Ty {
        self.tree.exprs[id as usize].ty
    }
    fn is_copy(&mut self, t: Ty) -> bool {
        let copy = self.l.c.lang.copy;
        self.l.holds(copy, t)
    }
    fn record(&mut self, local: u32, path: Vec<u32>, how: How, ty: Ty) {
        if how == How::Value && !self.own.contains(&local) && !self.is_copy(ty) {
            self.out.once = true;
        }
        self.out.changes |= how == How::Ref(true) && !self.own.contains(&local);
        let how = if self.is_move && how != How::Pointer { How::Value } else { how };
        if let Some(c) = self.out.list.iter_mut().find(|c| c.local == local && path.starts_with(&c.path)) {
            c.how = c.how.with(how);
            return;
        }
        let mut how = how;
        self.out.list.retain(|c| {
            let inner = c.local == local && c.path.starts_with(&path);
            if inner {
                how = how.with(c.how);
            }
            !inner
        });
        self.out.list.push(Capture { local, path, how, ty });
    }
    /// Before 2021, closures capture whole variables.
    fn whole(&mut self) {
        for c in std::mem::take(&mut self.out.list) {
            let how = match c.how {
                _ if c.path.is_empty() => c.how,
                _ if self.is_move => How::Value,
                how => how.max(How::Ref(false)),
            };
            if let Some(o) = self.out.list.iter_mut().find(|o| o.local == c.local) {
                o.how = o.how.with(how);
                continue;
            }
            let ty = match self.tree.locals.iter().find(|l| l.0 == c.local) {
                Some(l) if !c.path.is_empty() => l.1,
                _ => c.ty,
            };
            self.out.list.push(Capture { path: vec![], how, ty, ..c });
        }
    }
    fn inner(&mut self, n: u32) -> Rc<Captures> {
        let env = self.l.c.i.env.clone();
        let all = self.l.captures_of(n);
        self.l.c.i.env = env;
        all
    }
    fn value(&mut self, id: Id) {
        let tree = self.tree.clone();
        let t = self.ty(id);
        match &tree.exprs[id as usize].e {
            E::Local(_) | E::Field(..) | E::Index(..) | E::OverIndex(..) | E::Deref(_) | E::OverDeref(_) => {
                let how = match self.l.c.t.kind(t) {
                    // `x.writer.write()` borrows what the field points to, and does not take the
                    // field away; if it is taken away, no one can tell the difference. The same for
                    // `f(x)` with a parameter `x: &T`: a closure that does it can outlive `x`.
                    Kind::Ref(..) => How::Pointer,
                    _ if self.is_copy(t) => How::Ref(false),
                    _ => How::Value,
                };
                self.place(id, how);
            }
            E::Asm(_, ops) => {
                for o in ops.iter().filter(|o| o.role == ftl_expand::asm::Role::Value) {
                    o.input.iter().for_each(|&x| self.value(x));
                    o.output.iter().for_each(|&x| self.place(x, How::Ref(true)));
                }
            }
            E::Missing(_)
            | E::Int(_)
            | E::Float(_)
            | E::Str(_)
            | E::Bytes(_)
            | E::CStr(_)
            | E::Param(_)
            | E::Const(..)
            | E::Ahead(_)
            | E::Static(_)
            | E::Fn
            | E::Continue(_)
            | E::OffsetOf(..) => {}
            E::Adt(_, fields, base) => {
                fields.iter().for_each(|f| self.value(f.1));
                if let Some(b) = base {
                    let t = self.ty(*b);
                    let how = if self.is_copy(t) { How::Ref(false) } else { How::Value };
                    self.place(*b, how);
                }
            }
            E::Tuple(l) | E::Array(l) => l.iter().for_each(|&x| self.value(x)),
            E::Call(f, l) => {
                match self.l.c.t.kind(self.ty(*f)) {
                    Kind::Closure(n, _) if !self.inner(n).once => {
                        let changes = self.inner(n).changes;
                        self.place(*f, How::Ref(changes));
                    }
                    _ => self.value(*f),
                }
                l.iter().for_each(|&x| self.value(x));
            }
            E::CallTrait(tr, f, l) => {
                let lang = &self.l.c.lang;
                if *tr == lang.fn_once || *tr == lang.async_fn_once {
                    self.value(*f);
                } else {
                    let how = How::Ref(*tr == lang.call_mut || *tr == lang.async_fn_mut);
                    self.place(*f, how);
                }
                l.iter().for_each(|&x| self.value(x));
            }
            E::Ref(m, x) | E::Raw(m, x) => self.place(*x, How::Ref(*m)),
            E::Repeat(x) | E::Neg(x) | E::Not(x) | E::Cast(x) | E::Coerce(x) | E::Never(x) | E::Loop(_, x) | E::Labeled(_, x) | E::Try(x, ..) | E::Await(x) => {
                self.value(*x)
            }
            E::Bin(_, a, b) | E::And(a, b) | E::Or(a, b) | E::While(_, a, b) => {
                self.value(*a);
                self.value(*b);
            }
            E::Let(p, x) => self.matched(*x, &[*p]),
            E::Assign(a, b) | E::AssignOp(_, a, b) => {
                self.value(*b);
                self.place(*a, How::Ref(true));
            }
            E::Block(stmts, end) => {
                for s in stmts {
                    match s {
                        Stmt::Let(p, init, no) => {
                            match init {
                                Some(x) => self.matched(*x, &[*p]),
                                None => {
                                    self.pattern(*p);
                                }
                            }
                            no.iter().for_each(|&x| self.value(x));
                        }
                        Stmt::Super(p, init) => match init {
                            Some(x) => self.matched(*x, &[*p]),
                            None => _ = self.pattern(*p),
                        },
                        Stmt::Expr(x) => self.value(*x),
                    }
                }
                end.iter().for_each(|&x| self.value(x));
            }
            E::If(on, yes, no) => {
                self.value(*on);
                self.value(*yes);
                no.iter().for_each(|&x| self.value(x));
            }
            E::Match(on, arms) => {
                let pats: Vec<Pid> = arms.iter().map(|a| a.0).collect();
                self.matched(*on, &pats);
                for a in arms {
                    a.1.iter().for_each(|&x| self.value(x));
                    self.value(a.2);
                }
            }
            E::For(_, p, it, _, body) => {
                self.pattern(*p);
                self.value(*it);
                self.value(*body);
            }
            E::Break(_, x) | E::Return(x) | E::Panic(x) => x.iter().for_each(|&x| self.value(x)),
            E::Closure(n) => {
                let all = self.inner(*n);
                for c in &all.list {
                    let t = match c.how {
                        How::Ref(_) => self.l.pointee(c.ty),
                        _ => c.ty,
                    };
                    let how = if c.how == How::Value && self.is_copy(t) { How::Ref(false) } else { c.how };
                    self.record(c.local, c.path.clone(), how, t);
                }
            }
            E::Format(x) => x.args.iter().for_each(|&x| self.place(x, How::Ref(false))),
        }
    }
    fn place(&mut self, id: Id, how: How) {
        if let Some((l, path)) = F::path(&self.tree, id) {
            let t = self.ty(id);
            return self.record(l, path, how, t);
        }
        let tree = self.tree.clone();
        match &tree.exprs[id as usize].e {
            E::Field(x, _) => self.place(*x, how),
            E::Deref(x) => self.place(*x, How::Pointer),
            E::OverDeref(x) if self.l.is_box(self.ty(*x)) => self.place(*x, how),
            E::OverDeref(x) => self.place(*x, How::Ref(how == How::Ref(true))),
            E::Index(x, i) => {
                self.place(*x, how);
                self.value(*i);
            }
            E::OverIndex(x, i) => {
                self.place(*x, How::Ref(how == How::Ref(true)));
                self.value(*i);
            }
            _ => self.value(id),
        }
    }
    /// A value that patterns look at.
    fn matched(&mut self, on: Id, pats: &[Pid]) {
        if self.edition >= 2021
            && let Some((l, path)) = F::path(&self.tree, on)
        {
            pats.iter().for_each(|&p| self.parts(p, l, &path));
            return;
        }
        let mut how: Option<How> = None;
        for &p in pats {
            let own = self.pattern(p);
            how = how.zip(own).map(|(a, b)| a.with(b)).or(how).or(own);
        }
        self.place(on, how.unwrap_or(How::Ref(false)));
    }
    fn is_only_variant(&self, d: u32) -> bool {
        let d = &self.l.c.r.defs[d as usize];
        d.kind == K::Variant && self.l.variants(d.parent).len() == 1
    }
    /// The same for a local or a part of one, of which only what a pattern uses is captured: nothing
    /// for `let _ = x;`, and `x.0` for `let (a, _) = x;`.
    fn parts(&mut self, p: Pid, local: u32, path: &[u32]) {
        let tree = self.tree.clone();
        let pat = &tree.pats[p as usize];
        match &pat.p {
            P::Tuple(l) => l.iter().for_each(|&(k, x)| self.parts(x, local, &[path, &[k]].concat())),
            P::Adt(d, l) if self.l.c.r.defs[*d as usize].kind == K::Struct => {
                l.iter().for_each(|&(k, x)| self.parts(x, local, &[path, &[k]].concat()));
            }
            P::Adt(d, l) if self.is_only_variant(*d) => {
                l.iter().for_each(|&(k, x)| self.parts(x, local, &[path, &[in_variant(0, k)]].concat()));
            }
            P::Or(l) => l.iter().for_each(|&x| self.parts(x, local, path)),
            _ => {
                if let Some(how) = self.pattern(p) {
                    self.record(local, path.to_vec(), how, pat.ty);
                }
            }
        }
    }
    /// Notes the names of a pattern, and tells what it does with the value.
    fn pattern(&mut self, p: Pid) -> Option<How> {
        let tree = self.tree.clone();
        let pat = &tree.pats[p as usize];
        let mut out = None;
        match &pat.p {
            P::Wild => {}
            P::Bind(l, by, sub) => {
                self.own.insert(*l);
                out = Some(match by {
                    By::Value if self.is_copy(pat.ty) => How::Ref(false),
                    By::Value => How::Value,
                    By::Ref => How::Ref(false),
                    By::RefMut => How::Ref(true),
                });
                if let Some(s) = sub {
                    let own = self.pattern(*s);
                    out = out.zip(own).map(|(a, b)| a.with(b)).or(out);
                }
            }
            P::Value(_) | P::Range(..) => out = Some(How::Ref(false)),
            P::Adt(_, l) | P::Tuple(l) => {
                // Which variant it is.
                if let P::Adt(d, _) = pat.p
                    && self.l.c.r.defs[d as usize].kind == K::Variant
                    && !self.is_only_variant(d)
                {
                    out = Some(How::Ref(false));
                }
                for x in l {
                    out = out.max(self.pattern(x.1).map(|h| h.with(How::Ref(false))));
                }
            }
            P::Slice(a, r, b) => {
                // The length.
                if !matches!(self.l.c.t.kind(pat.ty), Kind::Array(..)) && !(a.is_empty() && b.is_empty() && r.is_some()) {
                    out = Some(How::Ref(false));
                }
                for &x in a.iter().chain(r).chain(b) {
                    out = out.max(self.pattern(x).map(|h| h.with(How::Ref(false))));
                }
            }
            P::Or(l) => {
                for &x in l {
                    let own = self.pattern(x);
                    out = out.zip(own).map(|(a, b)| a.with(b)).or(out).or(own);
                }
            }
            P::Deref(x) => {
                let inner = self.pattern(*x);
                out = inner.map(|i| if self.l.is_box(pat.ty) { i } else { How::Pointer });
            }
        }
        out
    }
}
