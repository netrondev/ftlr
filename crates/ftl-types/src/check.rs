//! The types of everything in a body.

use ftl_expand::asm::Line;
use ftl_expand::rules::text_of;
use ftl_resolve::To;
use ftl_syntax::lex::{END_GROUP, GROUP, IDENT, LIFETIME, NUMBER, kw};
use ftl_syntax::parse::qual;
use ftl_syntax::{As, Kind as K};

use std::borrow::Cow;
use std::rc::Rc;

use crate::format;
use crate::infer::{Answer, Need, Tri, VarKind};
use crate::items::{Bounds, Cx, In, key, number};
use crate::tree::{ANON, Asm, AsmOperand, By, Closure, E, Expr, Future, Id, P, Pat, Pid, Stmt, Tree};
use crate::ty::*;

/// What is known about the body being checked.
#[derive(Default)]
pub struct Body {
    pub owner: u32,
    scope: u32,
    /// What `return` gives.
    ret: Option<Ty>,
    loops: Vec<Loop>,
    /// Whether what follows cannot be reached.
    diverges: bool,
    /// The type of each local, by its number.
    pub locals: Vec<Ty>,
    /// Locals of this body.
    pub mine: Vec<u32>,
    /// Methods and associated functions that were looked up: tree, node, and what was found.
    pub found: Vec<(u32, u32, u32)>,
    pub errors: Vec<(u32, u32, Cow<'static, str>)>,
    /// Casts, which are looked at when everything else is known: the type before and after.
    casts: Vec<(Ty, Ty)>,
    pub tree: Tree,
    /// The expression and the pattern made last.
    out: Id,
    pout: Pid,
    /// Numbers of loops and blocks that `break` can leave.
    labels: u32,
    /// The `try` block around.
    in_try: Option<u32>,
    /// `impl Trait` in the result, and the variable for what it is.
    hidden: Vec<(u32, Ty)>,
    first_closure: usize,
    /// The node that is being looked at.
    at: (u32, u32),
}
const NONE: u32 = u32::MAX;
struct Loop {
    label: u64,
    /// The type of `break` values, for `loop` and labeled blocks.
    ty: Option<Ty>,
    broken: bool,
    id: u32,
    /// The values given so far.
    ids: Vec<Id>,
}

/// How a method is called on a receiver.
struct Found {
    item: u32,
    /// The arguments of the impl or trait.
    first: List,
    /// The receiver after dereferences and a reference.
    this: Ty,
    /// What it was dereferenced to, step by step; the last may be a slice for an array.
    steps: Vec<Ty>,
    by: Option<bool>,
}
#[derive(Clone, Copy)]
enum Candidate {
    /// Of an impl without a trait.
    Impl(u32, u32),
    /// Of a trait that is in scope.
    Trait(u32, u32),
    /// Of a trait that a bound names, with its arguments.
    Bound(u32, List),
}

impl Cx<'_> {
    fn text(&self, a: u32, tok: u32) -> &str {
        text_of(&self.r.s.text, self.r.ast(a).tokens.start[tok as usize])
    }
    fn fail(&mut self, b: &mut Body, a: u32, x: u32, what: impl Into<Cow<'static, str>>) -> Ty {
        b.errors.push((a, x, what.into()));
        ERROR
    }
    /// Two types that should be the same.
    fn differ(&mut self, b: &mut Body, a: u32, x: u32, found: Ty, wanted: Ty) {
        let (t, u) = (self.resolve(found), self.resolve(wanted));
        let what = format!("mismatched types: expected `{}`, found `{}`", self.show(u), self.show(t));
        self.fail(b, a, x, what);
    }
    fn field_text(&self, name: u32) -> String {
        // Those of tuples count down.
        if name > u32::MAX >> 1 { (u32::MAX - name).to_string() } else { self.r.s.names.get(name).to_string() }
    }
    fn lacks_field(&mut self, b: &mut Body, a: u32, x: u32, name: u32, of: Ty) -> Ty {
        let t = self.resolve(of);
        let what = format!("no field `{}` in `{}`", self.field_text(name), self.show(t));
        self.fail(b, a, x, what)
    }
    /// Tells about the fields that a literal or a pattern leaves out.
    fn all_fields(&mut self, b: &mut Body, at: (u32, u32), d: u32, fields: &[crate::items::Field], given: &[(u32, Id)]) {
        if given.len() >= fields.len() || self.r.defs[d as usize].kind == K::Union {
            return;
        }
        let left = (0..fields.len()).filter(|&k| !given.iter().any(|g| g.0 as usize == k));
        let left: Vec<String> = left.map(|k| format!("`{}`", self.field_text(fields[k].name))).collect();
        if !left.is_empty() {
            self.fail(b, at.0, at.1, format!("missing fields of `{}`: {}", self.name(d), left.join(", ")));
        }
    }
    fn here(&self, b: &Body) -> In {
        In { owner: b.owner, body: true, written: false }
    }
    fn reference(&mut self, m: bool, t: Ty) -> Ty {
        self.t.make(Kind::Ref(m, t))
    }
    /// The type after working on what is pending, if it is still a variable.
    pub fn known(&mut self, t: Ty) -> Ty {
        let t = self.shallow(t);
        if let Kind::Var(_) = self.t.kind(t) {
            self.progress();
            return self.shallow(t);
        }
        t
    }
    pub(crate) fn is_var(&self, t: Ty) -> bool {
        matches!(self.kind(t), Kind::Var(_))
    }

    // The tree.

    fn put(&mut self, b: &mut Body, e: E) -> Id {
        self.put_ty(b, e, ERROR)
    }
    fn put_ty(&mut self, b: &mut Body, e: E, ty: Ty) -> Id {
        b.out = b.tree.exprs.len() as u32;
        if e.may_panic() {
            b.tree.at.push((b.out, b.at.0, b.at.1));
        }
        b.tree.exprs.push(Expr { e, ty });
        b.out
    }
    /// Puts something around an expression, which keeps its number for those that refer to it.
    fn wrap(&mut self, b: &mut Body, id: Id, ty: Ty, f: impl FnOnce(Id) -> E) {
        if id == NONE {
            return;
        }
        let inner = b.tree.exprs.len() as u32;
        let old = std::mem::replace(&mut b.tree.exprs[id as usize], Expr { e: f(inner), ty });
        match b.tree.at.binary_search_by_key(&id, |p| p.0) {
            Ok(k) if old.e.may_panic() => {
                let (_, a, x) = b.tree.at[k];
                if !b.tree.exprs[id as usize].e.may_panic() {
                    b.tree.at.remove(k);
                }
                b.tree.at.push((inner, a, x));
            }
            // `x.count()` where `x` derefs to a number: the place is that of `x`.
            Err(k) if b.tree.exprs[id as usize].e.may_panic() => {
                let (a, x) = b.at;
                let n = self.r.s.asts[a as usize].nodes[(x & !ftl_expand::BY_TOKEN) as usize];
                b.tree.at.insert(k, (id, a, if n.kind == K::Method { n.a } else { x }));
            }
            _ => {}
        }
        b.tree.exprs.push(old);
    }
    fn pat(&mut self, b: &mut Body, p: P, ty: Ty) -> Pid {
        b.pout = b.tree.pats.len() as u32;
        b.tree.pats.push(Pat { p, ty });
        b.pout
    }
    /// An expression and its number.
    fn child(&mut self, b: &mut Body, a: u32, x: u32, want: Option<Ty>) -> (Ty, Id) {
        let t = self.expr(b, a, x, want);
        (t, b.out)
    }
    /// The function `d` as a value.
    fn function(&mut self, b: &mut Body, d: u32, args: &[Ty]) -> Id {
        let l = self.t.list(args);
        let t = self.t.make(Kind::FnDef(d, l));
        self.put_ty(b, E::Fn, t)
    }
    /// A function of a trait by name.
    fn method_of(&self, tr: u32, name: &str) -> u32 {
        self.items(tr).find(|&m| self.r.defs[m as usize].kind == K::Fn && self.r.s.names.get(self.r.defs[m as usize].name) == name).unwrap_or(0)
    }
    /// Coerces an expression and writes down how.
    fn coerce_at(&mut self, b: &mut Body, id: Id, from: Ty, to: Ty) -> bool {
        // A branch that only returns has no value to change.
        if from != NEVER && self.shallow(b.tree.exprs[id as usize].ty) == NEVER {
            return true;
        }
        self.i.steps.clear();
        let ok = self.coerce(from, to);
        for (s, t) in std::mem::take(&mut self.i.steps) {
            self.wrap(b, id, t, |x| match s {
                Step::Never => E::Never(x),
                Step::Deref => E::Deref(x),
                Step::OverDeref => E::OverDeref(x),
                Step::Ref(m) => E::Ref(m, x),
                Step::Coerce => E::Coerce(x),
            });
        }
        ok
    }
    /// `deref` that is written down.
    fn deref_at(&mut self, b: &mut Body, id: Id, t: Ty) -> Option<Ty> {
        let u = self.deref(t)?;
        let builtin = matches!(self.kind(t), Kind::Ref(..) | Kind::Ptr(..));
        self.wrap(b, id, u, |x| if builtin { E::Deref(x) } else { E::OverDeref(x) });
        Some(u)
    }
    /// Sees an array as a slice.
    fn slice_at(&mut self, b: &mut Body, id: Id, m: bool, array: Ty, slice: Ty) {
        let (r, s) = (self.reference(m, array), self.reference(m, slice));
        self.wrap(b, id, r, |x| E::Ref(m, x));
        self.wrap(b, id, s, E::Coerce);
        self.wrap(b, id, slice, E::Deref);
    }
    /// The checked body of a function, constant or static.
    pub fn tree(&mut self, d: u32) -> Rc<Tree> {
        if d & ANON != 0 {
            return self.anon_tree(d ^ ANON);
        }
        if let Some(t) = self.trees.get(&d) {
            return t.clone();
        }
        let old = (std::mem::take(&mut self.i), std::mem::take(&mut self.revealing));
        // It has room for all locals of the program, so it is used again.
        let mut b = self.spare.take().unwrap_or_default();
        self.body(d, &mut b);
        let open: Vec<Need> = self.i.failed.drain(..).chain(self.i.pending.drain(..)).collect();
        for w in open {
            let what = self.show_need(w).into();
            b.tree.problems.push((self.r.defs[d as usize].ast, self.r.defs[d as usize].node, what));
        }
        (self.i, self.revealing) = old;
        b.tree.shrink();
        let t = Rc::new(std::mem::take(&mut b.tree));
        self.spare = Some(b);
        self.trees.insert(d, t.clone());
        t
    }

    /// Checks a function, constant or static.
    pub fn body(&mut self, d: u32, b: &mut Body) {
        self.body_of(d, b, None);
    }
    /// The body of a constant in a type.
    pub fn anon_tree(&mut self, n: u32) -> Rc<Tree> {
        if let Some(t) = self.anon_trees.get(&n) {
            return t.clone();
        }
        let old = (std::mem::take(&mut self.i), std::mem::take(&mut self.revealing));
        let mut b = self.spare.take().unwrap_or_default();
        let (d, a, x, ..) = self.anon[n as usize];
        self.body_of(d, &mut b, Some((a, x, n)));
        (self.i, self.revealing) = old;
        b.tree.shrink();
        let t = Rc::new(std::mem::take(&mut b.tree));
        self.spare = Some(b);
        self.anon_trees.insert(n, t.clone());
        t
    }
    fn body_of(&mut self, d: u32, b: &mut Body, part: Option<(u32, u32, u32)>) {
        self.clear();
        self.i.krate = self.r.defs[d as usize].krate;
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let n = ast.nodes[def.node as usize];
        b.owner = d;
        b.scope = part.map_or(def.within, |p| self.anon[p.2 as usize].3);
        self.i.scope = b.scope;
        b.loops.clear();
        b.mine.clear();
        b.found.clear();
        b.errors.clear();
        b.diverges = false;
        b.casts.clear();
        b.tree = Tree { owner: d, number: part.map_or(d, |p| ANON | p.2), ..Tree::default() };
        b.labels = 0;
        b.in_try = None;
        b.hidden.clear();
        b.first_closure = self.closures.len();
        b.locals.resize(self.r.locals.len(), ERROR);
        let bounds = self.bounds(d);
        let mut env = self.elaborate(&bounds);
        self.i.local.clear();
        self.i.held.clear();
        self.i.env = std::rc::Rc::new(env.clone());
        for t in &mut env.traits {
            t.1 = self.normalize_list(t.1);
        }
        for t in &mut env.equal {
            t.1 = self.normalize_list(t.1);
            t.2 = self.normalize(t.2);
        }
        self.i.local.clear();
        self.i.held.clear();
        self.i.env = std::rc::Rc::new(env);
        // `#[define_opaque(T)]`: here `T` equals what it hides.
        for d in self.defined_here(d) {
            if let Kind::Opaque(n, _) = self.t.kind(d) {
                let v = self.hidden_ret(b, d);
                self.i.defines.push((n, v));
            }
        }
        if let Some((a, x, n)) = part {
            b.ret = Some(ERROR);
            let of = match self.anon[n as usize].4 {
                u32::MAX => USIZE,
                id => self.const_param_ty(id),
            };
            let t = self.expr(b, a, x, Some(of));
            let same = self.commit(|s| s.unify(t, of));
            b.tree.root = b.out;
            b.tree.ret = if same { of } else { t };
            self.finish(b);
            return;
        }
        let l = if def.kind == K::Variant { &[] } else { ast.list(n.a) };
        let (ret, value) = if def.kind == K::Fn {
            let sig = self.sig(d);
            let params: Vec<Ty> = self.given(d).into_iter().map(|t| self.normalize(t)).collect();
            let pats = self.params(b, def.ast, l[2], &params);
            b.tree.params = pats.into_iter().zip(params).collect();
            let mut ret = sig.ret;
            if l[5] & qual::ASYNC != 0 {
                if let Kind::Opaque(n, _) = self.t.kind(ret) {
                    ret = self.revealed[&n];
                }
                if let Kind::Closure(n, _) = self.t.kind(ret) {
                    ret = self.closures[n as usize].ret;
                }
            }
            let ret = self.hidden_ret(b, ret);
            (self.normalize(ret), l[4])
        } else if def.kind == K::Variant {
            // The value that it is given.
            (self.discriminant(def.parent), n.b)
        } else {
            let t = self.const_ty(d);
            (self.normalize(t), l[if def.kind == K::Static { 2 } else { 3 }])
        };
        b.ret = Some(ret);
        self.coerced(b, def.ast, value, ret);
        b.tree.root = b.out;
        b.tree.ret = ret;
        self.finish(b);
    }
    /// The types that a function's `#[define_opaque(..)]` names.
    fn defined_here(&mut self, d: u32) -> Vec<Ty> {
        let def = self.r.defs[d as usize];
        if def.kind != K::Fn || def.attrs == 0 {
            return vec![];
        }
        let Some(k) = self.r.s.names.find(b"define_opaque").and_then(|n| self.attribute(d, n)) else { return vec![] };
        let t = &self.r.ast(def.ast).tokens;
        let names: Vec<u32> = (k..t.data[k - 1] as usize).filter(|&k| t.kind[k] == IDENT).map(|k| t.data[k]).collect();
        let all: Vec<u32> =
            self.items(def.parent).filter(|&x| self.r.defs[x as usize].kind == K::TypeAlias && names.contains(&self.r.defs[x as usize].name)).collect();
        all.into_iter().map(|x| self.alias(x)).collect()
    }
    /// The function that says what is behind an alias for `impl Trait`.
    pub fn definer(&mut self, alias: u32) -> Option<u32> {
        let def = self.r.defs[alias as usize];
        let n = self.r.s.names.find(b"define_opaque")?;
        let all: Vec<u32> = self.items(def.parent).filter(|&x| self.r.defs[x as usize].kind == K::Fn).collect();
        all.into_iter().find(|&f| {
            let Some(k) = self.attribute(f, n) else { return false };
            let t = &self.r.ast(self.r.defs[f as usize].ast).tokens;
            (k..t.data[k - 1] as usize).any(|k| t.kind[k] == IDENT && t.data[k] == def.name)
        })
    }
    /// A type with `new` in the place of `old`.
    fn instead(&mut self, t: Ty, old: Ty, new: Ty) -> Ty {
        fn go(s: &mut Types, t: Ty, old: Ty, new: Ty) -> Ty {
            if t == old {
                return new;
            }
            if s.has(t, HIDDEN) { s.map_parts(t, &mut |s, x| go(s, x, old, new)) } else { t }
        }
        let u = go(&mut self.t, t, old, new);
        if u == t { t } else { self.normalize(u) }
    }
    /// Variables for each `impl Trait` in the result, which the body decides.
    fn hidden_ret(&mut self, b: &mut Body, t: Ty) -> Ty {
        if let Kind::Opaque(n, l) = self.t.kind(t) {
            if let Some(d) = self.i.defines.iter().find(|d| d.0 == n) {
                return d.1;
            }
            let v = self.var();
            b.hidden.push((n, v));
            let bounds = self.alias_bounds(self.t.kind(t));
            let mut mine = Bounds::default();
            for &(d, m) in &bounds.traits {
                let m = self.t.subst_list(m, l);
                let mut xs = self.t.get(m).to_vec();
                // `impl Ord` needs `PartialOrd<Self>`, and `impl Iterator<Item: Copy>` something of `Self::Item`.
                xs.iter_mut().for_each(|x| *x = self.instead(*x, t, v));
                mine.traits.push((d, self.t.list(&xs)));
            }
            for &(d, m, to) in &bounds.equal {
                let m = self.t.subst_list(m, l);
                let mut xs = self.t.get(m).to_vec();
                xs.iter_mut().for_each(|x| *x = self.instead(*x, t, v));
                // `trait Files: Walk<Feed = (Self::Entry, Self::Rest)>`
                let to = self.instead(to, t, v);
                let to = self.hidden_ret(b, to);
                mine.equal.push((d, self.t.list(&xs), to));
            }
            self.need_all(&mine, l);
            return v;
        }
        if let Kind::Adt(..) | Kind::Tuple(_) | Kind::Ref(..) = self.t.kind(t) {
            let mut parts = vec![];
            self.t.map_parts(t, &mut |_, x| {
                parts.push(x);
                x
            });
            let new: Vec<Ty> = parts.iter().map(|&x| self.hidden_ret(b, x)).collect();
            if new != parts {
                let mut k = 0;
                return self.t.map_parts(t, &mut |_, _| {
                    k += 1;
                    new[k - 1]
                });
            }
        }
        t
    }
    fn cast(&mut self, from: Ty, t: Ty) {
        let (from, t) = (self.shallow(from), self.shallow(t));
        // A number that is cast has its type from elsewhere.
        if from == t || (self.is_var(from) && matches!(self.t.kind(t), Kind::Prim(_))) || self.commit(|s| s.coerce(from, t)) {
            return;
        }
        // `*const T as *const _`, `&[T; N] as *const T`
        if let (Kind::Ptr(_, x) | Kind::Ref(_, x), Kind::Ptr(_, y)) = (self.t.kind(from), self.t.kind(t))
            && !self.commit(|s| s.unify(x, y))
            && let Kind::Array(x, _) = self.kind(x)
        {
            self.commit(|s| s.unify(x, y));
        }
    }
    /// What is still open after a body gets a default.
    fn finish(&mut self, b: &mut Body) {
        self.progress();
        for round in 0..2 {
            for v in 0..self.var_count() {
                let t = self.t.make(Kind::Var(v));
                if self.shallow(t) != t {
                    continue;
                }
                let to = match self.var_kind(v) {
                    VarKind::Int => I32,
                    VarKind::Float => F64,
                    VarKind::Any if round == 1 && self.var_info(v).never => UNIT,
                    _ => continue,
                };
                self.unify(t, to);
            }
            for (from, to) in std::mem::take(&mut b.casts) {
                self.cast(from, to);
            }
            self.progress();
        }
        for &l in &b.mine {
            b.locals[l as usize] = self.decided(b.locals[l as usize]);
            b.tree.locals.push((l, b.locals[l as usize]));
        }
        let mut tree = std::mem::take(&mut b.tree);
        tree.ret = self.decided(tree.ret);
        for p in &mut tree.params {
            p.1 = self.decided(p.1);
        }
        for p in &mut tree.pats {
            p.ty = self.decided(p.ty);
        }
        for x in &mut tree.exprs {
            x.ty = self.decided(x.ty);
            match &mut x.e {
                E::Const(_, l) => *l = self.decided_list(*l),
                E::Param(t) | E::For(_, _, _, t, _) | E::OffsetOf(t, _) => *t = self.decided(*t),
                E::Try(_, t, u, _) => (*t, *u) = (self.decided(*t), self.decided(*u)),
                _ => {}
            }
        }
        tree.problems = b.errors.clone();
        b.tree = tree;
        for k in b.first_closure..self.closures.len() {
            let (p, r) = (self.t.get(self.closures[k].params).to_vec(), self.closures[k].ret);
            let p: Vec<Ty> = p.into_iter().map(|t| self.decided(t)).collect();
            (self.closures[k].params, self.closures[k].ret) = (self.t.list(&p), self.decided(r));
        }
        for (n, v) in std::mem::take(&mut b.hidden) {
            let t = self.decided(v);
            self.revealed.insert(n, t);
        }
    }
    /// The type as other bodies may see it: what is open after an error means nothing there.
    fn decided(&mut self, t: Ty) -> Ty {
        fn go(s: &mut Types, t: Ty) -> Ty {
            match s.kind(t) {
                Kind::Var(_) => ERROR,
                _ if !s.has(t, INFER) => t,
                _ => s.map_parts(t, &mut go),
            }
        }
        let t = self.resolve(t);
        if self.t.has(t, INFER) { go(&mut self.t, t) } else { t }
    }
    fn decided_list(&mut self, l: List) -> List {
        if !self.t.any(l, INFER) {
            return l;
        }
        let l: Vec<Ty> = self.t.get(l).to_vec().into_iter().map(|t| self.decided(t)).collect();
        self.t.list(&l)
    }
    fn params(&mut self, b: &mut Body, a: u32, list: u32, types: &[Ty]) -> Vec<Pid> {
        let ast = self.r.ast(a);
        let mut out = vec![];
        let mut k = 0;
        for &p in ast.list(list) {
            let Some(p) = self.r.strip(a, p) else { continue };
            let n = ast.nodes[p as usize];
            let t = types.get(k).copied().unwrap_or(ERROR);
            k += 1;
            match n.kind {
                K::SelfParam => {
                    self.local(b, a, p, t);
                    self.bind(b, a, p, By::Value, None, t);
                }
                K::Param if n.a != 0 => self.pattern(b, a, n.a, t, None),
                _ => {
                    self.pat(b, P::Wild, t);
                }
            }
            out.push(b.pout);
        }
        out
    }
    fn bind(&mut self, b: &mut Body, a: u32, x: u32, by: By, sub: Option<Pid>, t: Ty) {
        let p = match self.r.at(a, x).to() {
            To::Local(l) => P::Bind(l, by, sub),
            _ => P::Wild,
        };
        self.pat(b, p, t);
    }
    fn local(&mut self, b: &mut Body, a: u32, x: u32, t: Ty) {
        if let To::Local(l) = self.r.at(a, x).to() {
            let old = b.locals[l as usize];
            if old != ERROR && b.mine.contains(&l) {
                // Another alternative of the same pattern.
                self.unify(old, t);
            } else {
                b.locals[l as usize] = t;
                b.mine.push(l);
            }
        }
    }

    // Coercion.

    /// Checks an expression that has to become `want`.
    fn coerced(&mut self, b: &mut Body, a: u32, x: u32, want: Ty) -> Ty {
        let t = self.expr(b, a, x, Some(want));
        if !self.coerce_at(b, b.out, t, want) {
            self.differ(b, a, x, t, want);
        }
        want
    }
    pub fn coerce(&mut self, from: Ty, to: Ty) -> bool {
        let (from, to) = (self.shallow(from), self.shallow(to));
        if from == to {
            return true;
        }
        let (f, t) = (self.t.kind(from), self.t.kind(to));
        match (f, t) {
            (Kind::Never, _) => {
                if let Kind::Var(v) = t {
                    self.var_info(v).never = true;
                }
                self.i.steps.push((Step::Never, to));
                true
            }
            (Kind::Var(_), _) | (_, Kind::Var(_)) => self.unify(from, to),
            (Kind::Ref(m, x), Kind::Ref(n, y)) if m || !n => {
                if self.can_unsize(x, y) {
                    self.i.steps.push((Step::Coerce, to));
                    return true;
                }
                if self.commit(|s| s.unify(x, y)) {
                    return true;
                }
                // `&String` for `&str`
                let mut at = x;
                self.i.steps.push((Step::Deref, x));
                for _ in 0..12 {
                    let Some(next) = self.deref(at) else { return false };
                    let builtin = matches!(self.kind(at), Kind::Ref(..) | Kind::Ptr(..));
                    self.i.steps.push((if builtin { Step::Deref } else { Step::OverDeref }, next));
                    at = next;
                    if self.commit(|s| s.unify(at, y)) {
                        self.i.steps.push((Step::Ref(n), to));
                        return true;
                    }
                }
                false
            }
            (Kind::Ref(m, x) | Kind::Ptr(m, x), Kind::Ptr(n, y)) if m || !n => {
                let unsized_ = self.can_unsize(x, y);
                if unsized_ {
                    self.i.steps.push((Step::Coerce, to));
                }
                unsized_ || self.unify(x, y)
            }
            (Kind::FnDef(..) | Kind::Closure(..), Kind::FnPtr(l, ..)) => {
                self.i.steps.push((Step::Coerce, to));
                let Some((params, ret)) = self.callable(f) else { return false };
                let n = l.1 - 1;
                params.1 == n && (0..n as usize).all(|k| self.unify(self.t.at(params, k), self.t.at(l, k))) && self.unify(ret, self.t.at(l, n as usize))
            }
            (Kind::Adt(d, l), Kind::Adt(e, m)) if d == e && l != m => {
                if self.commit(|s| s.unify(from, to)) {
                    return true;
                }
                // `Box<T>` for `Box<dyn X>`
                let steps = self.i.steps.len();
                let ok = (0..l.1 as usize).all(|k| {
                    let (x, y) = (self.t.at(l, k), self.t.at(m, k));
                    self.commit(|s| s.unify(x, y)) || self.can_unsize(x, y) || self.coerce(x, y)
                });
                self.i.steps.truncate(steps);
                self.i.steps.push((Step::Coerce, to));
                ok
            }
            _ => self.unify(from, to),
        }
    }
    /// `[T; N]` to `[T]`, or a type to `dyn Trait`, behind a pointer.
    fn can_unsize(&mut self, from: Ty, to: Ty) -> bool {
        let (from, to) = (self.shallow(from), self.shallow(to));
        match (self.t.kind(from), self.t.kind(to)) {
            (Kind::Array(x, _), Kind::Slice(y)) => self.unify(x, y),
            // The literal in `&3` is a number of some type.
            (Kind::Var(v), t) if !matches!(t, Kind::Dyn(..)) || self.var_kind(v) == VarKind::Any && !self.is_sized_var(v) => false,
            (Kind::Dyn(d, l, x, _), Kind::Dyn(e, m, y, _)) if d == e => {
                // Only `Send` and the like can go.
                let (a, b) = (self.autos_of(x), self.autos_of(y));
                if a == b || !b.iter().all(|t| a.contains(t)) || !self.unify_lists(l, m) {
                    return false;
                }
                // `Output = ..` of both, which may not be known yet in `from`.
                let (x, y) = (self.t.get(x).to_vec(), self.t.get(y).to_vec());
                y.chunks(2).all(|q| {
                    let p = x.chunks(2).find(|p| p[0] == q[0]);
                    p.is_none_or(|p| self.unify(p[1], q[1]))
                })
            }
            (_, Kind::Dyn(d, own, equal, _)) => {
                let mut xs = vec![from];
                xs.extend_from_slice(self.t.get(own));
                let args = self.t.list(&xs);
                self.need(d, args);
                let pairs = self.t.get(equal).to_vec();
                for p in pairs.chunks(2) {
                    let Kind::Name(n) = self.t.kind(p[0]) else { continue };
                    let name = self.r.defs[n as usize].name;
                    if let Some((n, args)) = self.assoc_in(d, args, name) {
                        self.i.pending.push(Need::Equal(n, args, p[1]));
                    }
                }
                true
            }
            (Kind::Adt(d, l), Kind::Adt(e, m)) if d == e && l.1 > 0 && l != m => {
                // The parameter that is the type of the last field.
                let (mut from, mut to) = (ERROR, ERROR);
                for k in 0..l.1 as usize {
                    let (x, y) = (self.t.at(l, k), self.t.at(m, k));
                    let objects = matches!((self.kind(x), self.kind(y)), (Kind::Dyn(..), Kind::Dyn(..))) && !self.probe(|s| s.unify(x, y));
                    // The type of `3` is a number's, though not known yet.
                    let is_known = !matches!(self.kind(x), Kind::Var(v) if self.var_kind(v) == VarKind::Any);
                    if self.is_certainly_open(y) && (objects || !self.is_certainly_open(x)) && is_known {
                        (from, to) = (x, y);
                    } else if !self.unify(x, y) {
                        return false;
                    }
                }
                to != ERROR && self.can_unsize(from, to)
            }
            _ => false,
        }
    }
    /// Finds one type for several branches; `ids` are those before, and `id` is the one of type `t`.
    fn join(&mut self, b: &mut Body, so_far: &mut Option<Ty>, ids: &mut Vec<Id>, id: Id, t: Ty, want: Option<Ty>) -> bool {
        ids.push(id);
        if let Some(w) = want
            && !self.is_var(w)
            // `Box::new(if ..)` where a `Box<dyn Fn()>` is expected.
            && (!self.is_open(w) || matches!(self.kind(w), Kind::FnPtr(..)))
        {
            // A `return` in a branch may have told only now what the closure gives.
            if let Some(old) = so_far.replace(w)
                && self.shallow(old) != self.shallow(w)
            {
                for &before in &ids[..ids.len() - 1] {
                    if !self.coerce_at(b, before, old, w) {
                        return false;
                    }
                }
            }
            return self.coerce_at(b, id, t, w);
        }
        let t = self.shallow(t);
        match *so_far {
            None => {
                *so_far = Some(t);
                true
            }
            Some(old) if self.shallow(old) == NEVER => {
                *so_far = Some(t);
                true
            }
            Some(old) => {
                let mark = self.i.steps.len();
                self.i.steps.truncate(mark);
                if self.commit(|s| s.coerce(t, old)) {
                    return self.coerce_at(b, id, t, old);
                }
                let before = ids.len() - 1;
                if self.commit(|s| s.coerce(old, t)) {
                    *so_far = Some(t);
                    for &i in &ids[..before] {
                        self.coerce_at(b, i, old, t);
                    }
                    return true;
                }
                // Two functions meet as a pointer.
                let k = self.kind(old);
                if let (Kind::FnDef(..) | Kind::Closure(..), Some((params, ret))) = (k, self.callable(k)) {
                    let mut xs = self.t.get(params).to_vec();
                    xs.push(ret);
                    let l = self.t.list(&xs);
                    let c = matches!(k, Kind::FnDef(d, _) if self.follows_c(d));
                    let binds = if let Kind::FnDef(d, _) = k { self.binds_of_fn(d) } else { Binds::default() };
                    let p = self.t.make(Kind::FnPtr(l, c, binds));
                    *so_far = Some(p);
                    for &i in &ids[..before] {
                        self.coerce_at(b, i, old, p);
                    }
                    return self.coerce_at(b, id, t, p);
                }
                false
            }
        }
    }
    /// What `*t` is, also for types with `Deref`.
    fn deref(&mut self, t: Ty) -> Option<Ty> {
        let t = self.known(t);
        match self.t.kind(t) {
            Kind::Ref(_, x) | Kind::Ptr(_, x) => Some(x),
            Kind::Adt(..) | Kind::Param(..) | Kind::Assoc(..) | Kind::Opaque(..) | Kind::Dyn(..) => {
                if self.lang.deref == 0 || self.has_trait(self.lang.deref, &[t]) == Tri::No {
                    return None;
                }
                let args = self.t.list(&[t]);
                let p = self.t.make(Kind::Assoc(self.lang.deref_target, args));
                Some(self.normalize(p))
            }
            _ => None,
        }
    }

    // Statements.

    /// The statements of a block, with those of macros in their place.
    fn statements(&self, a: u32, list: u32, out: &mut Vec<(u32, u32, bool)>) {
        let ast = self.r.ast(a);
        for &x in ast.list(list) {
            let Some(x) = self.r.strip(a, x) else { continue };
            let n = ast.nodes[x as usize];
            let (call, semi) = match n.kind {
                K::Semi => (self.r.strip(a, n.a).unwrap_or(0), true),
                _ => (x, false),
            };
            if ast.nodes[call as usize].kind == K::MacroCall
                && let Some(&b) = self.r.s.inside.get(&(a, call))
                && self.r.s.read_as[b as usize] == As::Statements
                && let Some(root) = self.r.strip(b, self.r.ast(b).root)
            {
                self.statements(b, self.r.ast(b).nodes[root as usize].a, out);
                if semi && let Some(l) = out.last_mut() {
                    l.2 = true;
                }
                continue;
            }
            out.push((a, x, semi));
        }
    }
    fn block(&mut self, b: &mut Body, a: u32, list: u32, want: Option<Ty>) -> Ty {
        let outer = b.scope;
        if let Some(&s) = self.r.blocks.get(&(a, list)) {
            b.scope = s;
            self.i.scope = s;
        }
        let mut all = vec![];
        self.statements(a, list, &mut all);
        let last = all.len();
        let mut value = None;
        let (mut stmts, mut end) = (vec![], None);
        for (k, &(a, x, semi)) in all.iter().enumerate() {
            let ast = self.r.ast(a);
            let n = ast.nodes[x as usize];
            match n.kind {
                K::Let => {
                    let l = ast.list(n.a);
                    let mut t = if l[1] != 0 {
                        let t = self.ty(self.here(b), a, l[1]);
                        self.normalize(t)
                    } else {
                        ERROR
                    };
                    let (mut init, mut or_else) = (None, None);
                    if l[2] != 0 {
                        if l[1] != 0 {
                            self.coerced(b, a, l[2], t);
                        } else {
                            t = self.expr(b, a, l[2], None);
                            // `let x = { return 1; }; break x;` where other breaks tell the type.
                            if self.shallow(t) == NEVER {
                                t = self.var();
                                self.coerce_at(b, b.out, NEVER, t);
                            }
                        }
                        init = Some(b.out);
                    } else if l[1] == 0 {
                        t = self.var();
                    }
                    if l[3] != 0 {
                        let d = b.diverges;
                        self.expr(b, a, l[3], Some(NEVER));
                        or_else = Some(b.out);
                        b.diverges = d;
                    }
                    self.pattern(b, a, l[0], t, None);
                    stmts.push(if n.b != 0 { Stmt::Super(b.pout, init) } else { Stmt::Let(b.pout, init, or_else) });
                }
                K::Semi => {
                    self.expr(b, a, n.a, None);
                    stmts.push(Stmt::Expr(b.out));
                }
                _ if (K::Fn..=K::MacroDef).contains(&n.kind) => {}
                _ if k + 1 == last && !semi => {
                    let mut t = self.expr(b, a, x, want);
                    let id = b.out;
                    // References change here and not after the block, so that `let` sees what it keeps.
                    if let Some(w) = want
                        && matches!((self.kind(t), self.kind(w)), (Kind::Ref(..), Kind::Ref(_, u)) if !self.is_var(u))
                        && self.commit(|s| s.coerce(t, w))
                    {
                        self.coerce_at(b, id, t, w);
                        t = w;
                    }
                    value = Some(t);
                    end = Some(id);
                }
                _ => {
                    // `if a {}` in the middle has no value.
                    let t = self.expr(b, a, x, if semi { None } else { Some(UNIT) });
                    if !semi {
                        self.coerce(t, UNIT);
                    }
                    stmts.push(Stmt::Expr(b.out));
                }
            }
        }
        b.scope = outer;
        self.i.scope = outer;
        self.put(b, E::Block(stmts.into(), end));
        match value {
            Some(t) => t,
            None if b.diverges => NEVER,
            None => UNIT,
        }
    }

    // Patterns.

    /// `by` is how names bind after going through references: `None` for by value, else whether `mut`.
    fn pattern(&mut self, b: &mut Body, a: u32, x: u32, want: Ty, by: Option<bool>) {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let (mut want, mut by) = (want, by);
        let whole = want;
        let mut through = vec![];
        // References are looked through, unless the pattern is about them.
        let sees_through = match n.kind {
            K::TuplePat | K::SlicePat | K::CallPat | K::StructPat => true,
            // Not `Type::NAME`, which may be a constant that is itself a reference.
            K::Path | K::Bind => {
                self.r.at(a, x).rest() == 0 && matches!(self.r.at(a, x).to(), To::Def(d) if matches!(self.r.defs[d as usize].kind, K::Struct | K::Variant))
            }
            _ => false,
        };
        if sees_through {
            loop {
                want = self.known(want);
                let Kind::Ref(m, t) = self.t.kind(want) else { break };
                through.push(want);
                by = Some(m && by != Some(false));
                want = t;
            }
        }
        b.pout = NONE;
        self.pattern_inner(b, a, x, want, by);
        if b.pout == NONE {
            self.pat(b, P::Wild, whole);
        }
        for t in through.into_iter().rev() {
            self.pat(b, P::Deref(b.pout), t);
        }
    }
    fn pattern_inner(&mut self, b: &mut Body, a: u32, x: u32, want: Ty, by: Option<bool>) {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let mut want = want;
        match n.kind {
            K::With => {
                if let Some(y) = self.r.strip(a, x) {
                    self.pattern(b, a, y, want, by);
                }
            }
            K::MacroCall => {
                let inside = self.r.s.inside.get(&(a, x)).copied();
                match inside.map(|c| (c, self.r.ast(c).root)) {
                    Some((c, root)) if self.r.ast(c).nodes[root as usize].kind != K::ArrayExpr => self.pattern(b, c, root, want, by),
                    // `stringify!(name)` and others that stand for a value.
                    _ => {
                        let t = self.expr(b, a, x, Some(want));
                        self.value_pattern(b, a, x, t, want);
                    }
                }
            }
            K::Bind => {
                if let To::Def(d) = self.r.at(a, x).to() {
                    let t = self.item_value(b, a, x, d, &[]);
                    self.value_pattern(b, a, x, t, want);
                    return;
                }
                let t = if n.b & 1 != 0 {
                    self.reference(n.b & 2 != 0, want)
                } else {
                    match by {
                        Some(m) if n.b & 2 == 0 => self.reference(m, want),
                        _ => want,
                    }
                };
                self.local(b, a, x, t);
                let how = match self.kind(t) {
                    _ if n.b & 1 != 0 => {
                        if n.b & 2 != 0 {
                            By::RefMut
                        } else {
                            By::Ref
                        }
                    }
                    _ if n.b & 2 != 0 => By::Value,
                    _ => by.map_or(By::Value, |m| if m { By::RefMut } else { By::Ref }),
                };
                let mut sub = None;
                if n.a != 0 {
                    self.pattern(b, a, n.a, want, by);
                    sub = Some(b.pout);
                }
                self.bind(b, a, x, how, sub, want);
            }
            K::Or => {
                let mut all = vec![];
                for &y in ast.list(n.a) {
                    self.pattern(b, a, y, want, by);
                    all.push(b.pout);
                }
                self.pat(b, P::Or(all), want);
            }
            K::RefPat | K::RefMutPat => {
                want = self.known(want);
                if let Some(m) = by
                    && !matches!(self.t.kind(want), Kind::Ref(..))
                {
                    // `&x` where the reference is one that was looked through.
                    let _ = m;
                    return self.pattern(b, a, n.a, want, None);
                }
                let t = match self.t.kind(want) {
                    Kind::Ref(_, t) => t,
                    _ => {
                        let v = self.var();
                        let r = self.reference(n.kind == K::RefMutPat, v);
                        if !self.unify(want, r) {
                            self.fail(b, a, x, "a reference pattern for something else");
                        }
                        v
                    }
                };
                self.pattern(b, a, n.a, t, None);
                self.pat(b, P::Deref(b.pout), want);
            }
            K::BoxPat => {
                let t = self.deref(want).unwrap_or(ERROR);
                self.pattern(b, a, n.a, t, by);
                self.pat(b, P::Deref(b.pout), want);
            }
            K::TuplePat => {
                let list: Vec<u32> = ast.list(n.a).iter().filter_map(|&y| self.r.strip(a, y)).collect();
                let rest = list.iter().position(|&y| ast.nodes[y as usize].kind == K::Rest);
                let l = match self.t.kind(want) {
                    Kind::Tuple(l) => l,
                    Kind::Var(_) if rest.is_none() => {
                        let xs: Vec<Ty> = list.iter().map(|_| self.var()).collect();
                        let l = self.t.list(&xs);
                        let t = self.t.make(Kind::Tuple(l));
                        self.unify(want, t);
                        l
                    }
                    _ => EMPTY,
                };
                let types = self.t.get(l).to_vec();
                let all = self.spread(b, a, &list, rest, &types, by);
                self.pat(b, P::Tuple(all), want);
            }
            K::SlicePat => {
                let list: Vec<u32> = ast.list(n.a).iter().filter_map(|&y| self.r.strip(a, y)).collect();
                let is_rest = |y: u32| {
                    let m = ast.nodes[y as usize];
                    m.kind == K::Rest || (m.kind == K::Bind && m.a != 0 && ast.nodes[m.a as usize].kind == K::Rest)
                };
                let others = list.iter().filter(|&&y| !is_rest(y)).count() as u64;
                // `let [a, b] = list.try_into()?;`
                want = self.known(want);
                if self.is_var(want) && others as usize == list.len() {
                    let t = self.var();
                    let n = self.t.make(Kind::Const(others));
                    let array = self.t.make(Kind::Array(t, n));
                    self.unify(want, array);
                    want = array;
                }
                if let Kind::Array(_, n) = self.t.kind(want)
                    && self.is_var(n)
                    && others as usize == list.len()
                {
                    let all = self.t.make(Kind::Const(others));
                    self.unify(n, all);
                }
                let t = match self.t.kind(want) {
                    Kind::Slice(t) | Kind::Array(t, _) => t,
                    _ => ERROR,
                };
                let (mut before, mut rest, mut after) = (vec![], None, vec![]);
                for &y in ast.list(n.a) {
                    let Some(y) = self.r.strip(a, y) else { continue };
                    let m = ast.nodes[y as usize];
                    if m.kind == K::Rest {
                        rest = Some(self.pat(b, P::Wild, ERROR));
                    } else if m.kind == K::Bind && m.a != 0 && ast.nodes[m.a as usize].kind == K::Rest {
                        // `rest @ ..`
                        let whole = match self.t.kind(want) {
                            Kind::Array(_, n) => {
                                let left = match self.kind(n) {
                                    Kind::Const(n) => self.t.make(Kind::Const(n.saturating_sub(others))),
                                    _ => UNKNOWN,
                                };
                                self.t.make(Kind::Array(t, left))
                            }
                            _ => self.t.make(Kind::Slice(t)),
                        };
                        let how = match by {
                            _ if m.b & 1 != 0 => {
                                if m.b & 2 != 0 {
                                    By::RefMut
                                } else {
                                    By::Ref
                                }
                            }
                            Some(m) => {
                                if m {
                                    By::RefMut
                                } else {
                                    By::Ref
                                }
                            }
                            None => By::Value,
                        };
                        let part = whole;
                        let whole = if m.b & 1 != 0 { self.reference(m.b & 2 != 0, whole) } else { by.map_or(whole, |m| self.reference(m, whole)) };
                        self.local(b, a, y, whole);
                        self.bind(b, a, y, how, None, part);
                        rest = Some(b.pout);
                    } else {
                        self.pattern(b, a, y, t, by);
                        if rest.is_some() { after.push(b.pout) } else { before.push(b.pout) }
                    }
                }
                self.pat(b, P::Slice(before, rest, after), want);
            }
            K::Rest | K::Wild => {
                self.pat(b, P::Wild, want);
            }
            K::CallPat | K::StructPat => {
                let Some((d, t)) = self.constructor(b, a, n.a) else {
                    self.fail(b, a, x, "no such struct or variant");
                    return;
                };
                self.pattern_type(b, a, x, t, want);
                let Kind::Adt(_, args) = self.kind(t) else { return };
                let mut all = vec![];
                let fields = self.fields(d);
                let list: Vec<u32> = ast.list(n.b).iter().filter_map(|&y| self.r.strip(a, y)).collect();
                if n.kind == K::CallPat {
                    let types: Vec<Ty> = fields.iter().map(|f| f.ty).collect();
                    let types: Vec<Ty> = types.into_iter().map(|t| self.instantiate(t, args)).collect();
                    let rest = list.iter().position(|&y| ast.nodes[y as usize].kind == K::Rest);
                    let all = self.spread(b, a, &list, rest, &types, by);
                    self.pat(b, P::Adt(d, all), want);
                    return;
                }
                let rest = list.iter().any(|&y| ast.nodes[y as usize].kind != K::FieldPat);
                for y in list {
                    let m = ast.nodes[y as usize];
                    if m.kind != K::FieldPat {
                        continue;
                    }
                    let name = self.field_name(a, m.tok);
                    let at = fields.iter().position(|f| f.name == name);
                    let t = match at {
                        Some(k) => self.instantiate(fields[k].ty, args),
                        None => self.lacks_field(b, a, y, name, want),
                    };
                    self.pattern(b, a, m.a, t, by);
                    all.push((at.unwrap_or(0) as u32, b.pout));
                }
                if !rest {
                    self.all_fields(b, (a, x), d, &fields, &all);
                }
                self.pat(b, P::Adt(d, all), want);
            }
            K::Range | K::RangeInclusive => {
                let mut ends = [None; 2];
                let mut at = want;
                for (k, y) in [n.a, n.b].into_iter().enumerate() {
                    if y != 0 {
                        let t = self.expr(b, a, y, Some(want));
                        let id = b.out;
                        while let (Kind::Ref(_, y), false) = (self.kind(at), matches!(self.kind(t), Kind::Ref(..))) {
                            at = self.known(y);
                        }
                        self.unify(t, at);
                        ends[k] = Some(id);
                    }
                }
                self.pat(b, P::Range(ends[0], ends[1], n.kind == K::RangeInclusive), at);
                self.through(b, want, at);
            }
            K::Path | K::Literal | K::Neg | K::Block => {
                let t = self.expr(b, a, x, Some(want));
                self.value_pattern(b, a, x, t, want);
            }
            _ => {
                self.fail(b, a, x, "a pattern that is not supported");
            }
        }
    }
    /// Goes through the references from `from` to `to` around the last pattern.
    fn through(&mut self, b: &mut Body, from: Ty, to: Ty) {
        let mut all = vec![];
        let mut at = self.shallow(from);
        while at != to
            && let Kind::Ref(_, t) = self.t.kind(at)
        {
            all.push(at);
            at = self.shallow(t);
        }
        for t in all.into_iter().rev() {
            self.pat(b, P::Deref(b.pout), t);
        }
    }
    /// The last expression as a pattern: a constant, or a struct or variant without fields.
    fn value_pattern(&mut self, b: &mut Body, a: u32, x: u32, t: Ty, want: Ty) {
        let id = b.out;
        self.pattern_type(b, a, x, t, want);
        let t = self.shallow(t);
        let mut at = self.shallow(want);
        // As many references as the constant itself does not have.
        let depth = |s: &Self, mut t: Ty| {
            let mut n = 0;
            while let Kind::Ref(_, u) = s.kind(t) {
                (t, n) = (u, n + 1);
            }
            n
        };
        for _ in depth(self, t)..depth(self, at) {
            if let Kind::Ref(_, u) = self.kind(at) {
                at = self.shallow(u);
            }
        }
        let p = match &b.tree.exprs[id as usize].e {
            E::Adt(d, fields, None) if fields.is_empty() => P::Adt(*d, vec![]),
            _ => {
                b.tree.exprs[id as usize].ty = t;
                P::Value(id)
            }
        };
        self.pat(b, p, at);
        self.through(b, want, at);
    }
    fn pattern_type(&mut self, b: &mut Body, a: u32, x: u32, t: Ty, want: Ty) {
        let (mut t, mut want) = (self.known(t), self.known(want));
        let open = |s: &Self, t: Ty| match s.t.kind(t) {
            Kind::Var(v) => s.var_kind(v) == VarKind::Any,
            k => matches!(k, Kind::Ref(..)),
        };
        // A string or a constant reference may match through references.
        while let (Kind::Ref(_, y), false) = (self.t.kind(want), open(self, t)) {
            want = self.known(y);
        }
        if let (Kind::Ref(_, x), Kind::Ref(_, y)) = (self.t.kind(t), self.t.kind(want)) {
            (t, want) = (self.known(x), self.known(y));
        }
        // `b".."` for a slice.
        if let (Kind::Array(x, _), Kind::Slice(y)) = (self.t.kind(t), self.t.kind(want)) {
            (t, want) = (x, y);
        }
        while let (Kind::Ref(_, y), false) = (self.t.kind(want), open(self, t)) {
            want = self.known(y);
        }
        if !self.unify(t, want) {
            if std::env::var_os("FTL_TYPES").is_some() {
                eprintln!("pattern {} for {}", self.show(t), self.show(want));
            }
            self.fail(b, a, x, "a pattern of another type");
        }
    }
    /// Patterns for a list of types, with a `..` somewhere.
    fn spread(&mut self, b: &mut Body, a: u32, list: &[u32], rest: Option<usize>, types: &[Ty], by: Option<bool>) -> Vec<(u32, Pid)> {
        let mut out = vec![];
        for (k, &y) in list.iter().enumerate() {
            let at = match rest {
                Some(r) if k == r => continue,
                Some(r) if k > r => (types.len() + k).wrapping_sub(list.len()),
                _ => k,
            };
            let t = types.get(at).copied().unwrap_or(ERROR);
            self.pattern(b, a, y, t, by);
            out.push((at as u32, b.pout));
        }
        out
    }
    /// A field's name as in `Field::name`: numbers count down from the largest.
    fn field_name(&self, a: u32, tok: u32) -> u32 {
        let t = &self.r.ast(a).tokens;
        if t.kind[tok as usize] == NUMBER { u32::MAX - number(self.text(a, tok)).unwrap_or(0) as u32 } else { t.data[tok as usize] }
    }
    /// The struct or variant that a path names, and its type.
    fn constructor(&mut self, b: &mut Body, a: u32, x: u32) -> Option<(u32, Ty)> {
        let ast = self.r.ast(a);
        if ast.nodes[x as usize].kind != K::Path {
            return None;
        }
        let r = self.r.at(a, x);
        let cx = self.here(b);
        if let To::Def(d) = r.to()
            && r.rest() == 0
            && self.r.defs[d as usize].kind == K::Variant
        {
            return Some((d, self.path_ty(cx, a, x, 0)));
        }
        let segs = ast.list(ast.nodes[x as usize].a);
        if r.rest() == 1 {
            // `Self::Variant`, or through an alias.
            let t = self.path_ty(cx, a, x, 1);
            let t = self.shallow(t);
            if let Kind::Adt(d, _) = self.t.kind(t)
                && self.r.defs[d as usize].kind == K::Enum
            {
                let name = ast.tokens.data[ast.nodes[*segs.last()? as usize].tok as usize];
                if let Some(v) = self.item(d, name, true) {
                    b.found.push((a, x, v));
                    return Some((v, t));
                }
            }
        }
        let t = self.path_ty(cx, a, x, 0);
        let t = self.normalize(t);
        match self.kind(t) {
            Kind::Adt(d, _) if self.r.defs[d as usize].kind != K::Enum => Some((d, t)),
            _ => None,
        }
    }

    // Paths as values.

    /// The type of an item used as a value. `first` are the arguments of the impl or trait it is in.
    fn item_value(&mut self, b: &mut Body, a: u32, x: u32, d: u32, first: &[Ty]) -> Ty {
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let segs = if n.kind == K::Path { ast.list(n.a) } else { &[] };
        let last = segs.last().copied().unwrap_or(0);
        let cx = self.here(b);
        match def.kind {
            K::Fn => {
                let args = self.args(cx, d, a, last, first);
                self.need_bounds(d, args);
                self.put(b, E::Fn);
                self.t.make(Kind::FnDef(d, args))
            }
            K::Const | K::Static => {
                let args = if def.kind == K::Const { self.args(cx, d, a, last, first) } else { EMPTY };
                let t = self.const_ty(d);
                if def.kind == K::Const {
                    self.need_bounds(d, args);
                    self.put(b, E::Const(d, args));
                } else {
                    self.put(b, E::Static(d));
                }
                self.instantiate(t, args)
            }
            K::Struct | K::Variant => {
                let of = if def.kind == K::Variant { def.parent } else { d };
                let t = if n.kind == K::Path {
                    self.path_ty(cx, a, x, 0)
                } else {
                    let args = self.fresh(of);
                    self.t.make(Kind::Adt(of, args))
                };
                self.need_adt(t);
                self.value_of(b, d, t)
            }
            _ => self.fail(b, a, x, "not a value"),
        }
    }
    /// The bounds of a struct tell what a closure in it takes.
    fn need_adt(&mut self, t: Ty) {
        if let Kind::Adt(d, args) = self.kind(t)
            && self.t.get(args).iter().any(|&t| self.is_var(t))
        {
            self.need_bounds(d, args);
        }
    }
    /// A struct or variant as a value of type `t`, or as a function that makes one.
    fn value_of(&mut self, b: &mut Body, d: u32, t: Ty) -> Ty {
        match (self.body_kind(d), self.kind(t)) {
            (K::Tuple, Kind::Adt(_, args)) => {
                self.put(b, E::Fn);
                self.t.make(Kind::FnDef(d, args))
            }
            _ => {
                self.put(b, E::Adt(d, [].into(), None));
                t
            }
        }
    }
    fn path(&mut self, b: &mut Body, a: u32, x: u32) -> Ty {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let r = self.r.at(a, x);
        let segs = ast.list(n.a);
        let cx = self.here(b);
        if r.rest() == 0 {
            match r.to() {
                To::Local(l) => {
                    self.put(b, E::Local(l));
                    return b.locals[l as usize];
                }
                To::Param(id) => {
                    self.put(b, E::Param(self.params[id as usize]));
                    let t = self.const_param_ty(id);
                    return self.normalize(t);
                }
                To::SelfType(d) => {
                    let t = self.self_ty(d);
                    let t = self.normalize(t);
                    let Kind::Adt(s, _) = self.kind(t) else { return ERROR };
                    return self.value_of(b, s, t);
                }
                To::Def(d) => {
                    let around = self.around(d);
                    if self.r.defs[around as usize].kind != K::Trait {
                        return self.item_value(b, a, x, d, &[]);
                    }
                    // `Trait::name` or `<T as Trait>::name`
                    let (this, at) = if n.b != 0 {
                        let q = ast.nodes[n.b as usize];
                        let t = self.ty(cx, a, q.a);
                        (t, *ast.list(ast.nodes[q.b as usize].a).last().unwrap_or(&0))
                    } else {
                        (self.var(), segs[segs.len().saturating_sub(2)])
                    };
                    let given = at != 0 && ast.nodes[at as usize].a != 0;
                    let first = if n.b == 0 && !given { self.fresh(around) } else { self.args(cx, around, a, at, &[this]) };
                    let first = self.normalize_list(first);
                    let first = self.t.get(first).to_vec();
                    b.found.push((a, x, d));
                    return self.item_value(b, a, x, d, &first);
                }
                _ => return self.fail(b, a, x, "not a value"),
            }
        }
        let t = self.path_ty(cx, a, x, 1);
        let t = self.known(t);
        let name = ast.tokens.data[ast.nodes[*segs.last().unwrap() as usize].tok as usize];
        if let Kind::Adt(d, _) = self.t.kind(t)
            && self.r.defs[d as usize].kind == K::Enum
            && let Some(v) = self.item(d, name, true)
        {
            b.found.push((a, x, v));
            return self.value_of(b, v, t);
        }
        match self.find(b, t, name, true) {
            Some(f) => {
                b.found.push((a, x, f.item));
                let first = self.t.get(f.first).to_vec();
                self.item_value(b, a, x, f.item, &first)
            }
            None => {
                if std::env::var_os("FTL_TYPES").is_some() {
                    eprintln!("no {} of {}", self.r.s.names.get(name), self.show(t));
                }
                self.fail(b, a, x, "no such associated item")
            }
        }
    }

    // Methods.

    /// Finds a method for a receiver, or with `path` an item of the type itself.
    fn find(&mut self, b: &mut Body, t: Ty, name: u32, path: bool) -> Option<Found> {
        // The receiver and what it dereferences to.
        let mut steps = vec![self.known(t)];
        while !path && steps.len() < 12 {
            let last = steps[steps.len() - 1];
            // The only impl of `Deref` for a `Foo<_>` tells what `_` is, but only if it is needed.
            if self.tells_more(last)
                && let Some(f) = self.among(b, steps.clone(), name, false)
            {
                return Some(f);
            }
            let Some(t) = self.deref_step(last) else { break };
            let t = self.known(t);
            if steps.contains(&t) {
                break;
            }
            steps.push(t);
        }
        if !path && let Kind::Array(t, _) = self.kind(steps[steps.len() - 1]) {
            let t = self.t.make(Kind::Slice(t));
            steps.push(t);
        }
        self.among(b, steps, name, path)
    }
    /// Whether `*x` for an `x: t` makes something known about `t`.
    fn tells_more(&mut self, t: Ty) -> bool {
        if !matches!(self.kind(t), Kind::Adt(..)) {
            return false;
        }
        let t = self.resolve(t);
        self.t.has(t, INFER) && self.probe(|s| s.deref_step(t).is_some() && s.resolve(t) != t)
    }
    fn among(&mut self, b: &mut Body, steps: Vec<Ty>, name: u32, path: bool) -> Option<Found> {
        let mut own = vec![];
        for &s in &steps {
            self.inherent(s, name, &mut own);
        }
        let mut others = vec![];
        // The trait of the impl around is in scope too.
        let of = self.trait_around(b.owner);
        if let Some(all) = self.in_traits.get(&name) {
            let all = all.clone();
            let visible = self.r.traits_in(b.scope);
            for m in all {
                let t = self.r.defs[m as usize].parent;
                if t == of || visible.binary_search(&t).is_ok() {
                    others.push(Candidate::Trait(m, t));
                }
            }
        }
        let krate = self.r.defs[b.owner as usize].krate;
        let mut kept = vec![];
        for list in [&own, &others] {
            let ok = |s: &mut Self, c: Candidate| match c {
                Candidate::Impl(m, i) => {
                    let (m_def, i) = (s.r.defs[m as usize], s.r.defs[i as usize]);
                    let ast = s.r.ast(m_def.ast);
                    s.is_stable(m, krate) && s.r.can_see(m_def.ast, ast.list(ast.nodes[m_def.node as usize].a)[0], i.within, b.scope)
                }
                Candidate::Trait(m, _) => s.is_stable(m, krate),
                Candidate::Bound(..) => true,
            };
            kept.push(list.iter().copied().filter(|&c| ok(self, c)).collect::<Vec<_>>());
        }
        // Macros of the standard library may use what the crate itself may not.
        let all = (own, others);
        let fewer = (kept[0].len(), kept[1].len()) != (all.0.len(), all.1.len());
        if fewer && let Some(f) = self.first_of(&steps, &kept[0], &kept[1], path) {
            return Some(f);
        }
        self.first_of(&steps, &all.0, &all.1, path)
    }
    /// The first candidate that fits one of the types that a receiver can be seen as.
    fn first_of(&mut self, steps: &[Ty], own: &[Candidate], others: &[Candidate], path: bool) -> Option<Found> {
        if path {
            return self.pick(own, steps[0], true).or_else(|| self.pick(others, steps[0], true)).map(|f| f.0);
        }
        for (k, &s) in steps.iter().enumerate() {
            if self.is_var(s) && !matches!(self.kind(s), Kind::Var(v) if self.var_kind(v) != VarKind::Any) {
                return None;
            }
            let (r, m) = (self.reference(false, s), self.reference(true, s));
            for (this, by) in [(s, None), (r, Some(false)), (m, Some(true))] {
                if let Some((f, _)) = self.pick(own, this, false).or_else(|| self.pick(others, this, false)) {
                    return Some(Found { steps: steps[..=k].to_vec(), by, ..f });
                }
            }
            if let Kind::Ptr(true, t) = self.kind(s) {
                let p = self.t.make(Kind::Ptr(false, t));
                if let Some((f, _)) = self.pick(own, p, false).or_else(|| self.pick(others, p, false)) {
                    return Some(Found { steps: steps[..=k].to_vec(), ..f });
                }
            }
        }
        None
    }
    /// As `deref`, but raw pointers are not looked through.
    fn deref_step(&mut self, t: Ty) -> Option<Ty> {
        if let Kind::Ptr(..) = self.kind(t) { None } else { self.deref(t) }
    }
    /// Items with this name that belong to the type itself, or that bounds give it.
    /// The trait of the trait or impl that an item is in, also for a function inside of a function.
    fn trait_around(&mut self, d: u32) -> u32 {
        let mut d = d;
        while d != 0 {
            let def = self.r.defs[d as usize];
            match def.kind {
                K::Impl => return self.implementation(d).of.map_or(0, |t| t.0),
                K::Trait => return d,
                K::Mod | K::File => return 0,
                K::Block => d = self.r.outer.get(&d).copied().unwrap_or(0),
                _ => d = def.parent,
            }
        }
        0
    }
    fn inherent(&mut self, t: Ty, name: u32, out: &mut Vec<Candidate>) {
        let k = self.t.kind(t);
        if let Some(key) = key(k)
            && let Some(all) = self.inherent.get(&(key, name))
        {
            out.extend(all.iter().map(|&m| Candidate::Impl(m, self.r.defs[m as usize].parent)));
        }
        let mut bounds = vec![];
        match k {
            Kind::Dyn(d, own, ..) => {
                let mut first = vec![t];
                first.extend_from_slice(self.t.get(own));
                let first = self.t.list(&first);
                bounds = self.elaborate(&Bounds { traits: vec![(d, first)], equal: vec![] }).traits;
            }
            // For associated types only the traits in scope count, as for other types.
            Kind::Param(..) => {
                let env = self.i.env.clone();
                bounds.extend(env.traits.iter().filter(|b| self.t.at(b.1, 0) == t));
            }
            _ => {}
        }
        for (k, &(d, args)) in bounds.iter().enumerate() {
            if let Some(m) = self.item(d, name, true) {
                // With several bounds of one trait, its arguments are open.
                let same = |o: &(u32, List)| o.0 == d && o.1 != args;
                if bounds[..k].iter().any(|o| o.0 == d) {
                    continue;
                }
                out.push(if bounds[k..].iter().any(same) { Candidate::Trait(m, d) } else { Candidate::Bound(m, args) });
            }
        }
    }
    /// The first candidate that fits a receiver of exactly this type.
    fn pick(&mut self, all: &[Candidate], this: Ty, path: bool) -> Option<(Found, ())> {
        let mut maybe = None;
        for &c in all {
            match self.probe(|s| s.fits(c, this, path).0) {
                Tri::Yes => {
                    maybe = Some(c);
                    break;
                }
                Tri::Maybe if maybe.is_none() => maybe = Some(c),
                _ => {}
            }
        }
        let c = maybe?;
        let (_, item, first) = self.fits(c, this, path);
        Some((Found { item, first, this, steps: vec![], by: None }, ()))
    }
    fn fits(&mut self, c: Candidate, this: Ty, path: bool) -> (Tri, u32, List) {
        let (item, first) = match c {
            Candidate::Impl(m, i) => (m, self.fresh(i)),
            Candidate::Trait(m, t) => (m, self.fresh(t)),
            Candidate::Bound(m, args) => (m, args),
        };
        let no = (Tri::No, item, first);
        if path {
            let t = match c {
                Candidate::Impl(_, i) => {
                    let t = self.implementation(i).this;
                    self.instantiate(t, first)
                }
                _ => self.t.at(first, 0),
            };
            if !self.unify(t, this) {
                return no;
            }
        } else {
            let def = self.r.defs[item as usize];
            let ast = self.r.ast(def.ast);
            if def.kind != K::Fn {
                return no;
            }
            let params = ast.list(ast.list(ast.nodes[def.node as usize].a)[2]);
            let is_method = params.iter().find_map(|&p| self.r.strip(def.ast, p)).is_some_and(|p| ast.nodes[p as usize].kind == K::SelfParam);
            if !is_method {
                return no;
            }
            // In old editions `array.into_iter()` is that of the slice.
            if self.method_edition < 2024 && item == self.lang.into_iter {
                match self.kind(this) {
                    Kind::Array(..) if self.method_edition < 2021 => return no,
                    Kind::Adt(d, l) if d == self.lang.owned_box && matches!(self.kind(self.t.at(l, 0)), Kind::Slice(_)) => return no,
                    _ => {}
                }
            }
            let t = self.sig(item).params[0];
            // The method's own parameters are not in there.
            let t = self.instantiate(t, first);
            if !self.unify(t, this) {
                return no;
            }
        }
        let y = match c {
            Candidate::Impl(_, i) => {
                if !self.sized_args(i, first) || self.lacks_auto(i, first) {
                    return no;
                }
                let from = self.i.pending.len();
                self.need_bounds(i, first);
                let all: Vec<Need> = self.i.pending[from..].to_vec();
                match self.all_hold(&all, 0) {
                    Tri::No => return no,
                    y => y,
                }
            }
            Candidate::Trait(_, t) => match self.holds(Need::Trait(t, first), 0) {
                Tri::No => return no,
                y => y,
            },
            Candidate::Bound(..) => Tri::Yes,
        };
        (y, item, first)
    }

    // Calls.

    /// Checks arguments against parameters; closures come last, when more is known about them.
    #[allow(clippy::too_many_arguments)]
    fn arguments(&mut self, b: &mut Body, a: u32, list: &[u32], params: &[Ty], ret: Ty, want: Option<Ty>, variadic: bool) -> Vec<Id> {
        let ast = self.r.ast(a);
        // What the result has to be tells about the parameters.
        let mut hints = params.to_vec();
        if let Some(w) = want
            && !self.is_var(w)
            // `&take(&mut list)` for a `&[T]` does not make a `[T]`.
            && !self.is_certainly_open(w)
            && self.t.has(ret, INFER)
        {
            hints = self.probe(|s| {
                let vars = s.var_count();
                // `Arc::new(|x| ..)` for an `Arc<dyn Fn(u8)>`: what `T` cannot be still tells about `x`.
                let before = std::mem::replace(&mut s.i.any_size, true);
                let fits = s.unify(ret, w);
                s.i.any_size = before;
                if !fits {
                    return params.to_vec();
                }
                // Nobody knows the new variables of a trial afterwards.
                let known = |s: &mut Self| -> Option<Vec<Ty>> {
                    let new: Vec<Ty> = params.iter().map(|&t| s.resolve(t)).collect();
                    let lasts = s.var_count() == vars || !new.iter().any(|&t| s.any_var(t, &|v| v >= vars));
                    lasts.then_some(new)
                };
                let new = known(s);
                // `Native::new(|(ctx, value)| ..)`, where `value` is a `<D as Data>::Value`.
                let more = if list.iter().any(|&x| ast.nodes[x as usize].kind == K::Closure) {
                    s.names_of_the_known();
                    known(s)
                } else {
                    None
                };
                more.or(new).unwrap_or_else(|| params.to_vec())
            });
        }
        let list: Vec<u32> = list.iter().filter_map(|&x| self.r.strip(a, x)).collect();
        if list.len() != params.len() && !(variadic && list.len() > params.len()) {
            let x = list.first().copied().unwrap_or(0);
            self.fail(b, a, x, "wrong number of arguments");
        }
        let mut ids = vec![NONE; list.len()];
        // With only one impl, `[T]: PartialOrd<_>` tells what the argument of `partial_cmp` becomes.
        // `impl P<&[u8]>` tells the same for a `p.go(b"abc")`.
        if params.iter().any(|&p| self.is_var(p) || matches!(self.kind(p), Kind::Ref(_, t) if self.is_var(t))) {
            self.progress();
        }
        for closures in [false, true] {
            if closures {
                self.progress();
            }
            for (k, &x) in list.iter().enumerate() {
                if (ast.nodes[x as usize].kind == K::Closure) != closures {
                    continue;
                }
                let Some(&p) = params.get(k) else {
                    self.expr(b, a, x, None);
                    ids[k] = b.out;
                    continue;
                };
                let hint = if closures && self.is_var(hints[k]) || matches!(self.kind(hints[k]), Kind::Adt(..)) && self.is_certainly_open(hints[k]) {
                    p
                } else {
                    hints[k]
                };
                let t = self.expr(b, a, x, Some(hint));
                ids[k] = b.out;
                // The `error` of `parse().map_err(|error| Box::new(error))` is no `dyn Error`.
                if let Kind::Var(v) = self.kind(t) {
                    self.make_sized(v);
                }
                // An argument is never a `dyn Trait` itself, though `Box::new` may be asked for a box of one.
                let open = self.is_open(hint);
                // In `f<I: Iterator<Item = K>, K>(i: I, key: &K)` the first argument tells what the second becomes.
                // In `Or::or(a, &mut b)` it may tell that the only impl has a `&B` there.
                let is_place = matches!(self.kind(t), Kind::Ref(..) | Kind::Ptr(..) | Kind::Adt(..) | Kind::FnDef(..));
                if k > 0 && (is_place && self.is_var(p) || matches!(self.kind(p), Kind::Ref(_, t) if self.is_var(t))) {
                    self.progress();
                }
                let to = if hint != p && !open && self.commit(|s| s.coerce(t, hint) && s.unify(hint, p)) { hint } else { p };
                if !self.coerce_at(b, ids[k], t, to) {
                    self.differ(b, a, x, t, to);
                }
            }
        }
        ids
    }
    fn call(&mut self, b: &mut Body, a: u32, x: u32, want: Option<Ty>) -> Ty {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let args = ast.list(n.b);
        let (mut f, at) = self.child(b, a, n.a, None);
        for _ in 0..12 {
            f = self.known(f);
            let k = self.t.kind(f);
            if let Some((params, ret)) = self.callable(k) {
                let variadic = match k {
                    Kind::FnDef(d, _) => self.sig(d).variadic,
                    Kind::FnPtr(..) => true,
                    _ => false,
                };
                let params = self.t.get(params).to_vec();
                if let Kind::FnDef(d, l) = k
                    && args.len() > params.len()
                    && let constants = self.legacy_constants(d)
                    && constants.len() + params.len() == args.len()
                {
                    let first = l.1 as usize - constants.len();
                    let cx = self.here(b);
                    for (k, &c) in constants.iter().enumerate() {
                        let v = self.constant(cx, a, args[c]);
                        self.unify(self.t.at(l, first + k), v);
                    }
                    let args: Vec<u32> = args.iter().enumerate().filter(|(k, _)| !constants.contains(k)).map(|x| *x.1).collect();
                    let ids = self.arguments(b, a, &args, &params, ret, want, false);
                    self.put(b, E::Call(at, ids.into()));
                    return ret;
                }
                let ids = self.arguments(b, a, args, &params, ret, want, variadic);
                self.put(b, E::Call(at, ids.into()));
                return ret;
            }
            if matches!(k, Kind::Error | Kind::Var(_)) {
                break;
            }
            if !matches!(k, Kind::Ref(..)) {
                // `F: Fn(A) -> B`, and `F: AsyncFn(A) -> B`, which gives a future.
                let lang = &self.lang;
                for d in [lang.call, lang.call_mut, lang.fn_once, lang.async_fn, lang.async_fn_mut, lang.async_fn_once] {
                    let params: Vec<Ty> = args.iter().map(|_| self.var()).collect();
                    let tuple = self.t.tuple(&params);
                    let l = self.t.list(&[f, tuple]);
                    let mut more = vec![];
                    if d != 0 && self.holds(Need::Trait(d, l), 0) != Tri::No && matches!(self.select(d, l, 0, &mut more), Answer::Yes(_)) {
                        self.i.pending.extend(more);
                        let lang = &self.lang;
                        let gives = match d {
                            _ if d == lang.async_fn || d == lang.async_fn_mut => lang.call_ref_future,
                            _ if d == lang.async_fn_once => lang.call_once_future,
                            _ => lang.fn_once_output,
                        };
                        let p = self.t.make(Kind::Assoc(gives, l));
                        let ret = self.normalize(p);
                        // `Box<dyn Fn(*const T)>` tells through its implementation what it takes.
                        if params.iter().any(|&p| self.is_var(self.shallow(p))) {
                            self.progress();
                        }
                        let ids = self.arguments(b, a, args, &params, ret, want, false);
                        // The arguments become a tuple, whose type has to be the one of the bound.
                        for (&id, &p) in ids.iter().zip(&params) {
                            let from = b.tree.exprs.get(id as usize).map_or(ERROR, |e| e.ty);
                            if let (Kind::Ref(true, t), Kind::Ref(false, _)) = (self.kind(from), self.kind(p)) {
                                self.wrap(b, id, t, E::Deref);
                                self.wrap(b, id, p, |x| E::Ref(false, x));
                            } else if let (Kind::Ptr(..), Kind::Ptr(..)) | (Kind::Ref(..), Kind::Ptr(..)) = (self.kind(from), self.kind(p)) {
                                let (from, p) = (self.resolve(from), self.resolve(p));
                                if from != p {
                                    self.wrap(b, id, p, E::Coerce);
                                }
                            }
                        }
                        self.put(b, E::CallTrait(d, at, ids.into()));
                        return ret;
                    }
                }
            }
            match self.deref_at(b, at, f) {
                Some(t) => f = t,
                None => break,
            }
        }
        for &x in args {
            self.expr(b, a, x, None);
        }
        if f == ERROR { ERROR } else { self.fail(b, a, x, "this cannot be called") }
    }
    fn method(&mut self, b: &mut Body, a: u32, x: u32, want: Option<Ty>) -> Ty {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let m = ast.list(n.b);
        let (seg, args) = (m[0], ast.list(m[1]));
        let (t, this) = self.child(b, a, n.a, None);
        let name = ast.tokens.data[ast.nodes[seg as usize].tok as usize];
        let t = self.known(t);
        self.method_edition = self.edition(b, a, ast.nodes[seg as usize].tok);
        let Some(f) = self.find(b, t, name, false) else {
            for &x in args {
                self.expr(b, a, x, None);
            }
            return if t == ERROR {
                ERROR
            } else if self.is_var(t) {
                self.fail(b, a, seg, "the type of the receiver is not known")
            } else {
                let t = self.resolve(t);
                let what = format!("no method `{}` for `{}`", self.r.s.names.get(name), self.show(t));
                self.fail(b, a, seg, what)
            };
        };
        b.found.push((a, seg, f.item));
        for w in f.steps.windows(2) {
            let (from, to) = (w[0], w[1]);
            match self.kind(from) {
                Kind::Array(..) => self.slice_at(b, this, f.by == Some(true), from, to),
                Kind::Ref(..) | Kind::Ptr(..) => self.wrap(b, this, to, E::Deref),
                _ => self.wrap(b, this, to, E::OverDeref),
            }
        }
        if let Some(m) = f.by {
            self.wrap(b, this, f.this, |x| E::Ref(m, x));
        }
        let first = self.t.get(f.first).to_vec();
        let cx = self.here(b);
        let all = self.args(cx, f.item, a, seg, &first);
        self.need_bounds(f.item, all);
        let sig = self.sig(f.item);
        let params: Vec<Ty> = sig.params.iter().map(|&t| self.instantiate(t, all)).collect();
        let ret = self.instantiate(sig.ret, all);
        self.unify(params[0], f.this);
        let mut ids = vec![this];
        ids.extend(self.arguments(b, a, args, &params[1..], ret, want, sig.variadic));
        let callee = self.t.make(Kind::FnDef(f.item, all));
        let callee = self.put_ty(b, E::Fn, callee);
        self.put(b, E::Call(callee, ids.into()));
        ret
    }
    /// The result of `trait::method(args)` for an operator.
    fn operator(&mut self, d: u32, this: Ty, other: Option<Ty>) -> Option<Ty> {
        if d == 0 {
            return None;
        }
        let args = match other {
            Some(o) => self.t.list(&[this, o]),
            None => self.t.list(&[this]),
        };
        if self.holds(Need::Trait(d, args), 0) == Tri::No {
            return None;
        }
        self.i.pending.push(Need::Trait(d, args));
        let Some(out) = self.items(d).find(|&m| self.r.defs[m as usize].kind == K::TypeAlias) else { return Some(UNIT) };
        let p = self.t.make(Kind::Assoc(out, args));
        Some(self.normalize(p))
    }

    // Expressions.

    pub fn expr(&mut self, b: &mut Body, a: u32, x: u32, want: Option<Ty>) -> Ty {
        b.out = NONE;
        let around = std::mem::replace(&mut b.at, (a, x));
        let t = self.expr_inner(b, a, x, want);
        b.at = around;
        if b.out == NONE {
            self.put(b, E::Missing("an expression"));
        }
        b.tree.exprs[b.out as usize].ty = t;
        if self.shallow(t) == NEVER {
            b.diverges = true;
        }
        t
    }
    fn number_type(&mut self, s: &str, float: bool) -> Ty {
        let s = if s.starts_with("0x") { s.find(['i', 'u']).map_or("", |k| &s[k..]) } else { s };
        for (k, p) in ftl_resolve::PRIMITIVES.iter().enumerate().take(19).skip(3) {
            if s.ends_with(p) {
                return prim(k as u32);
            }
        }
        let float = float || (!s.starts_with("0x") && !s.starts_with("0b") && s.contains(['e', 'E', '.']));
        self.var_of(if float { VarKind::Float } else { VarKind::Int })
    }
    fn literal(&mut self, a: u32, tok: u32, want: Option<Ty>) -> Ty {
        let t = &self.r.ast(a).tokens;
        if t.kind[tok as usize] == IDENT {
            return BOOL;
        }
        let s = self.text(a, tok).to_string();
        if t.kind[tok as usize] == NUMBER {
            let n = self.number_type(&s, t.data[tok as usize] != 0);
            if let (Kind::Var(v), Some(w)) = (self.t.kind(n), want) {
                let w = match self.kind(w) {
                    Kind::Prim(1) => U8,
                    Kind::Ptr(..) | Kind::FnPtr(..) => USIZE,
                    Kind::Prim(p) if if self.var_kind(v) == VarKind::Int { is_int(p) } else { is_float(p) } => prim(p as u32),
                    _ => return n,
                };
                self.unify(n, w);
            }
            return n;
        }
        match s.as_bytes()[0] {
            b'\'' => CHAR,
            b'b' if s.as_bytes()[1] == b'\'' => U8,
            b'b' => {
                let n = byte_len(&s);
                let n = self.t.make(Kind::Const(n));
                let t = self.t.make(Kind::Array(U8, n));
                self.reference(false, t)
            }
            b'c' => {
                let t = self.t.make(Kind::Adt(self.lang.CStr, EMPTY));
                self.reference(false, t)
            }
            _ => self.reference(false, STR),
        }
    }
    fn expr_inner(&mut self, b: &mut Body, a: u32, x: u32, want: Option<Ty>) -> Ty {
        if x == 0 {
            self.put(b, E::Tuple([].into()));
            return UNIT;
        }
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let l = |k: usize| ast.list(n.a)[k];
        match n.kind {
            K::With => match self.r.strip(a, x) {
                Some(y) => self.expr(b, a, y, want),
                None => {
                    self.put(b, E::Tuple([].into()));
                    UNIT
                }
            },
            K::Paren => {
                let r = self.expr(b, a, n.a, want);
                // The place of what is inside starts with the bracket, except that of a method's name.
                if let Ok(k) = b.tree.at.binary_search_by_key(&b.out, |p| p.0)
                    && (b.tree.at[k].1, b.tree.at[k].2) == (a, n.a)
                    && self.r.s.asts[a as usize].nodes[n.a as usize].kind != K::Method
                {
                    b.tree.at[k].2 = x;
                }
                r
            }
            K::Literal => {
                let e = self.literal_value(a, n.tok);
                self.put(b, e);
                self.literal(a, n.tok, want)
            }
            K::Path => self.path(b, a, x),
            K::MacroCall => self.macro_call(b, a, x, want),
            K::Builtin => {
                let name = self.r.s.names.get(ast.tokens.data[n.tok as usize]);
                match name {
                    "offset_of" => {
                        let t = self.ty(self.here(b), a, n.a);
                        let steps = self.offset_steps(b, a, n.b, t);
                        self.put(b, E::OffsetOf(t, steps.into()));
                        USIZE
                    }
                    _ => self.var(),
                }
            }
            K::Call => self.call(b, a, x, want),
            K::Method => self.method(b, a, x, want),
            K::Block => self.block_expr(b, a, x, want),
            K::Semi => {
                self.expr(b, a, n.a, None);
                self.put(b, E::Block([Stmt::Expr(b.out)].into(), None));
                UNIT
            }
            K::FieldOf => self.field(b, a, x),
            K::Index => self.index_expr(b, a, x),
            K::TupleExpr => {
                let wants = match want.map(|w| self.kind(w)) {
                    Some(Kind::Tuple(l)) => self.t.get(l).to_vec(),
                    _ => vec![],
                };
                let (mut xs, mut ids) = (vec![], vec![]);
                for &y in ast.list(n.a) {
                    let Some(y) = self.r.strip(a, y) else { continue };
                    let w = wants.get(ids.len()).copied();
                    let (t, id) = self.child(b, a, y, w);
                    ids.push(id);
                    // An element is coerced where it can be.
                    xs.push(match w {
                        Some(w) if !self.is_var(w) && self.commit(|s| s.coerce(t, w)) => {
                            self.coerce_at(b, id, t, w);
                            w
                        }
                        _ => t,
                    });
                }
                self.put(b, E::Tuple(ids.into()));
                self.t.tuple(&xs)
            }
            K::ArrayExpr => {
                let w = match want.map(|w| self.kind(w)) {
                    Some(Kind::Array(t, _) | Kind::Slice(t)) => Some(t),
                    _ => None,
                };
                let mut one = None;
                let list: Vec<u32> = ast.list(n.a).iter().filter_map(|&y| self.r.strip(a, y)).collect();
                let mut ids = vec![];
                for &y in &list {
                    let (t, id) = self.child(b, a, y, w.filter(|&w| one.is_none() || !self.is_var(w)).or(one));
                    if !self.join(b, &mut one, &mut ids, id, t, w) {
                        self.fail(b, a, y, "elements of different types");
                    }
                }
                self.put(b, E::Array(ids.into()));
                let t = one.or(w).unwrap_or_else(|| self.var());
                let n = self.t.make(Kind::Const(list.len() as u64));
                self.t.make(Kind::Array(t, n))
            }
            K::Repeat => {
                let w = match want.map(|w| self.kind(w)) {
                    Some(Kind::Array(t, _) | Kind::Slice(t)) => Some(t),
                    _ => None,
                };
                let (mut t, id) = self.child(b, a, n.a, w);
                if let Some(w) = w
                    && self.commit(|s| s.coerce(t, w))
                {
                    self.coerce_at(b, id, t, w);
                    t = w;
                }
                self.put(b, E::Repeat(id));
                let cx = self.here(b);
                let n = self.constant(cx, a, n.b);
                self.t.make(Kind::Array(t, n))
            }
            K::StructExpr => self.struct_expr(b, a, x, want),
            K::Ref | K::RefMut => {
                let m = n.kind == K::RefMut;
                let w = match want.map(|w| self.kind(w)) {
                    // A slice says what the elements of an array are.
                    Some(Kind::Ref(_, t) | Kind::Ptr(_, t)) => Some(t),
                    _ => None,
                };
                let (t, id) = self.child(b, a, n.a, w);
                self.put(b, E::Ref(m, id));
                self.reference(m, t)
            }
            K::RawConst | K::RawMut => {
                let (t, id) = self.child(b, a, n.a, None);
                self.put(b, E::Raw(n.kind == K::RawMut, id));
                self.t.make(Kind::Ptr(n.kind == K::RawMut, t))
            }
            K::Deref => {
                let (t, id) = self.child(b, a, n.a, None);
                match self.deref_at(b, id, t) {
                    Some(t) => t,
                    None if t == ERROR => ERROR,
                    None => self.fail(b, a, x, "this cannot be dereferenced"),
                }
            }
            K::Neg | K::Not => {
                let (t, id) = self.child(b, a, n.a, want);
                let mut t = self.known(t);
                // `let x: i64 = -text.parse()?;`
                if let (Some(w), Kind::Var(v)) = (want, self.t.kind(t))
                    && self.var_kind(v) == VarKind::Any
                    && let w = self.known(w)
                    && matches!(self.t.kind(w), Kind::Prim(_))
                    && self.commit(|s| s.unify(t, w))
                {
                    t = w;
                }
                self.put(b, if n.kind == K::Neg { E::Neg(id) } else { E::Not(id) });
                match self.t.kind(t) {
                    Kind::Prim(_) | Kind::Never | Kind::Error => t,
                    Kind::Var(v) if self.var_kind(v) != VarKind::Any => t,
                    _ => {
                        let d = if n.kind == K::Neg { self.lang.neg } else { self.lang.not };
                        match self.operator(d, t, None) {
                            Some(u) => {
                                let f = self.function(b, self.method_of(d, if n.kind == K::Neg { "neg" } else { "not" }), &[t]);
                                self.put(b, E::Call(f, [id].into()));
                                u
                            }
                            None => self.fail(b, a, x, "no such operator"),
                        }
                    }
                }
            }
            K::And | K::LogicOr => {
                self.coerced(b, a, n.a, BOOL);
                let (d, first) = (b.diverges, b.out);
                self.coerced(b, a, n.b, BOOL);
                b.diverges = d;
                self.put(b, if n.kind == K::And { E::And(first, b.out) } else { E::Or(first, b.out) });
                BOOL
            }
            K::LetCond => {
                let (t, id) = self.child(b, a, n.b, None);
                self.pattern(b, a, n.a, t, None);
                self.put(b, E::Let(b.pout, id));
                BOOL
            }
            K::Mul | K::Div | K::Rem | K::Add | K::Sub | K::Shl | K::Shr | K::BitAnd | K::BitXor | K::BitOr => self.binary(b, a, x, n.kind),
            K::Eq | K::Ne | K::Lt | K::Gt | K::Le | K::Ge => {
                let (t, left) = self.child(b, a, n.a, None);
                let t = self.known(t);
                // `slice != if .. { ARRAY } else { OTHER }`: branches would have to become the hint.
                let branches = matches!(ast.nodes[n.b as usize].kind, K::If | K::Match | K::Block) && !self.is_simple(t);
                // `strings == ["a"]`: the elements are not of the same type on both sides.
                let mut y = n.b;
                while matches!(ast.nodes[y as usize].kind, K::Ref | K::Paren) {
                    y = ast.nodes[y as usize].a;
                }
                let mixed = ast.nodes[y as usize].kind == K::ArrayExpr && self.has_adt_elements(t);
                let (u, right) = self.child(b, a, n.b, (!branches && !mixed).then_some(t));
                let u = self.known(u);
                if self.is_simple(t) && self.is_simple(u) {
                    if !self.unify(t, u) && !self.coerce(u, t) && !self.coerce(t, u) {
                        self.differ(b, a, x, u, t);
                    }
                    self.put(b, E::Bin(n.kind, left, right));
                    return BOOL;
                }
                let d = if matches!(n.kind, K::Eq | K::Ne) { self.lang.partial_eq } else { self.lang.partial_ord };
                let mut to = u;
                if self.operator(d, t, Some(u)).is_none() && t != NEVER && u != NEVER {
                    if !self.commit(|s| s.coerce(u, t)) {
                        self.fail(b, a, x, "no such comparison");
                    }
                    self.coerce_at(b, right, u, t);
                    to = t;
                }
                let name = match n.kind {
                    K::Eq => "eq",
                    K::Ne => "ne",
                    K::Lt => "lt",
                    K::Gt => "gt",
                    K::Le => "le",
                    _ => "ge",
                };
                let f = self.function(b, self.method_of(d, name), &[t, to]);
                let (rt, ru) = (self.reference(false, t), self.reference(false, to));
                let left = self.put_ty(b, E::Ref(false, left), rt);
                let right = self.put_ty(b, E::Ref(false, right), ru);
                self.put(b, E::Call(f, [left, right].into()));
                BOOL
            }
            K::Assign => {
                if ast.nodes[n.a as usize].kind == K::Infer {
                    let (t, id) = self.child(b, a, n.b, None);
                    let p = self.pat(b, P::Wild, t);
                    self.put(b, E::Block([Stmt::Let(p, Some(id), None)].into(), None));
                    return UNIT;
                }
                self.assign(b, a, n.a, n.b);
                UNIT
            }
            K::AssignOp => {
                let (t, left) = self.child(b, a, n.a, None);
                let t = self.known(t);
                let (u, right) = self.child(b, a, n.b, None);
                let u = self.known(u);
                let op = self.op_kind(a, n.tok);
                self.put(b, E::AssignOp(op, left, right));
                if self.is_simple(t) && self.is_simple(u) {
                    if !matches!(op, K::Shl | K::Shr) && !self.unify(t, u) {
                        self.fail(b, a, x, "an operator on different types");
                    }
                    return UNIT;
                }
                let d = self.op_trait(op, true);
                let mut u = u;
                let mut found = self.operator(d, t, Some(u)).is_some();
                if !found && t != ERROR && u != ERROR {
                    // As in `binary`: `string += &other`.
                    let v = self.var();
                    if self.operator(d, t, Some(v)).is_some() {
                        self.progress();
                        found = self.coerce_at(b, right, u, v);
                        u = v;
                    }
                }
                if !found && t != ERROR && u != ERROR {
                    self.fail(b, a, x, "no such operator");
                }
                let method = self.items(d).find(|&m| self.r.defs[m as usize].kind == K::Fn).unwrap_or(0);
                let f = self.function(b, method, &[t, u]);
                let r = self.reference(true, t);
                let left = self.put_ty(b, E::Ref(true, left), r);
                self.put(b, E::Call(f, [left, right].into()));
                UNIT
            }
            K::Cast => {
                let cx = self.here(b);
                let t = self.ty(cx, a, n.b);
                let t = self.normalize(t);
                // Only a literal becomes the type that it is cast to.
                let mut y = n.a;
                while matches!(ast.nodes[y as usize].kind, K::Paren | K::Neg | K::Not) {
                    y = ast.nodes[y as usize].a;
                }
                let hint = match self.t.kind(t) {
                    Kind::Prim(_) if ast.nodes[y as usize].kind != K::Literal => None,
                    // `Pin::into_inner_unchecked(p) as *mut _` gives a reference first.
                    // The branches of `if .. { a } else { b } as *mut T` only have to agree with each other.
                    Kind::Ptr(..) if matches!(ast.nodes[y as usize].kind, K::Call | K::Method | K::If | K::Match | K::Block) => None,
                    _ => Some(t),
                };
                let (from, id) = self.child(b, a, n.a, hint);
                // `&vec as &[u8]`
                let from = match (self.kind(from), self.t.kind(t)) {
                    (Kind::Ref(..), Kind::Ref(..)) if from != t && self.commit(|s| s.coerce(from, t)) => {
                        self.coerce_at(b, id, from, t);
                        t
                    }
                    _ => from,
                };
                if from != t {
                    b.casts.push((from, t));
                }
                self.put(b, E::Cast(id));
                t
            }
            K::Try => {
                let (t, id) = self.child(b, a, n.a, None);
                let t = self.known(t);
                if t == ERROR {
                    return ERROR;
                }
                let of_try = self.trait_of(self.lang.from_residual);
                let args = self.t.list(&[t]);
                let mut kinds = [ERROR; 2];
                for (k, residual) in [false, true].into_iter().enumerate() {
                    if let Some(m) = self.try_part(residual) {
                        let p = self.t.make(Kind::Assoc(m, args));
                        kinds[k] = self.normalize(p);
                    }
                }
                if let Some(r) = b.ret {
                    let l = self.t.list(&[r, kinds[1]]);
                    self.need(of_try, l);
                    let to = self.t.make(Kind::FnDef(self.lang.from_residual, l));
                    let branch = self.t.make(Kind::FnDef(self.lang.branch, args));
                    self.put(b, E::Try(id, branch, to, b.in_try));
                }
                // `fails()?;` where nothing says what it would have given.
                if let Kind::Var(v) = self.kind(kinds[0])
                    && self.var_kind(v) == VarKind::Any
                {
                    self.i.vars[v as usize].never = true;
                }
                kinds[0]
            }
            K::Await => {
                let t = self.expr(b, a, n.a, None);
                let of = b.out;
                let t = self.known(t);
                if self.lang.future_output == 0 || self.lang.into_future == 0 {
                    return ERROR;
                }
                let args = self.t.list(&[t]);
                self.need(self.around(self.lang.into_future), args);
                let ret = self.sig(self.lang.into_future).ret;
                let future = self.instantiate(ret, args);
                let f = self.function(b, self.lang.into_future, &[t]);
                let of = self.put_ty(b, E::Call(f, [of].into()), future);
                self.put(b, E::Await(of));
                let args = self.t.list(&[future]);
                let p = self.t.make(Kind::Assoc(self.lang.future_output, args));
                self.normalize(p)
            }
            K::Range | K::RangeInclusive => self.range(b, a, x, want),
            K::If => {
                let outer = b.diverges;
                self.coerced(b, a, l(0), BOOL);
                let (cond, on) = (b.diverges, b.out);
                let mut t = None;
                let (u, yes) = self.child(b, a, l(1), want);
                let then = b.diverges;
                b.diverges = cond;
                if l(2) == 0 {
                    self.coerce_at(b, yes, u, UNIT);
                    b.diverges = cond || outer;
                    self.put(b, E::If(on, yes, None));
                    self.note_edition(b, a, n.tok);
                    return UNIT;
                }
                let mut ids = vec![];
                let first = self.join(b, &mut t, &mut ids, yes, u, want);
                let (v, no) = self.child(b, a, l(2), want);
                b.diverges = cond || (then && b.diverges);
                if !(first && self.join(b, &mut t, &mut ids, no, v, want)) {
                    self.fail(b, a, x, "branches of different types");
                }
                self.put(b, E::If(on, yes, Some(no)));
                self.note_edition(b, a, n.tok);
                self.joined(b, t, u, v, want)
            }
            K::Match => {
                let (mut t, on) = self.child(b, a, n.a, None);
                let mut pats = ast.list(n.b).iter().filter_map(|&arm| Some(ast.nodes[ast.list(ast.nodes[self.r.strip(a, arm)? as usize].a)[0] as usize].kind));
                if self.shallow(t) == NEVER && pats.any(|k| k == K::Literal) {
                    // `match return { 1 => .. }`
                    t = self.var();
                }
                let (mut ids, mut arms) = (vec![], vec![]);
                let cond = b.diverges;
                let mut one = None;
                let mut all = true;
                let mut any = false;
                for &arm in ast.list(n.b) {
                    let Some(arm) = self.r.strip(a, arm) else { continue };
                    let m = ast.list(ast.nodes[arm as usize].a);
                    b.diverges = cond;
                    self.pattern(b, a, m[0], t, None);
                    let p = b.pout;
                    let mut guard = None;
                    if m[1] != 0 {
                        self.coerced(b, a, m[1], BOOL);
                        guard = Some(b.out);
                    }
                    let (u, id) = self.child(b, a, m[2], want);
                    arms.push((p, guard, id));
                    all &= b.diverges;
                    any = true;
                    if !self.join(b, &mut one, &mut ids, id, u, want) {
                        self.fail(b, a, m[2], "arms of different types");
                    }
                }
                self.put(b, E::Match(on, arms.into()));
                b.diverges = cond || (all && any) || !any;
                if !any || (all && one.is_some_and(|t| self.shallow(t) == NEVER)) {
                    return NEVER;
                }
                one.unwrap_or(NEVER)
            }
            K::While => {
                let id = self.enter(b, self.label(a, l(2)), None);
                let d = b.diverges;
                self.coerced(b, a, l(0), BOOL);
                let on = b.out;
                self.unit(b, a, l(1));
                b.diverges = d;
                b.loops.pop();
                self.put(b, E::While(id, on, b.out));
                UNIT
            }
            K::For => {
                let (t, it) = self.child(b, a, l(1), None);
                let t = self.known(t);
                let (item, it, next) = self.iterate(b, a, l(1), t, it);
                let id = self.enter(b, self.label(a, l(3)), None);
                let d = b.diverges;
                self.pattern(b, a, l(0), item, None);
                let p = b.pout;
                self.unit(b, a, l(2));
                b.diverges = d;
                b.loops.pop();
                self.put(b, E::For(id, p, it, next, b.out));
                UNIT
            }
            K::Loop => {
                let id = self.enter(b, self.label(a, n.b), want.filter(|w| !self.is_var(*w)));
                let d = b.diverges;
                self.unit(b, a, n.a);
                let l = b.loops.pop().unwrap();
                b.diverges = d || !l.broken;
                self.put(b, E::Loop(id, b.out));
                if l.broken { l.ty.unwrap_or(UNIT) } else { NEVER }
            }
            K::Break => {
                let label = self.label(a, n.b);
                let at = self.labeled(b, label, true);
                let w = at.and_then(|k| b.loops[k].ty);
                let t = if n.a != 0 { self.expr(b, a, n.a, w) } else { UNIT };
                let value = (n.a != 0).then_some(b.out);
                if let Some(k) = at {
                    b.loops[k].broken = true;
                    let mut one = b.loops[k].ty;
                    if let Some(id) = value {
                        let mut ids = std::mem::take(&mut b.loops[k].ids);
                        let ok = match w {
                            Some(w) if !self.is_var(w) || ids.is_empty() => self.coerce_at(b, id, t, w),
                            _ => self.join(b, &mut one, &mut ids, id, t, None),
                        };
                        if !ok {
                            self.fail(b, a, x, "`break` with another type");
                        }
                        b.loops[k].ty = one;
                        b.loops[k].ids = ids;
                    } else if let Some(w) = w {
                        self.coerce(UNIT, w);
                    }
                    self.put(b, E::Break(b.loops[k].id, value));
                }
                NEVER
            }
            K::Continue => {
                let label = self.label(a, n.b);
                let at = self.labeled(b, label, false);
                if let Some(k) = at {
                    self.put(b, E::Continue(b.loops[k].id));
                }
                NEVER
            }
            K::Return => {
                let r = b.ret.unwrap_or(ERROR);
                if n.a != 0 {
                    self.coerced(b, a, n.a, r);
                    self.put(b, E::Return(Some(b.out)));
                } else {
                    self.coerce(UNIT, r);
                    self.put(b, E::Return(None));
                }
                NEVER
            }
            K::Become | K::Yeet => {
                self.expr(b, a, n.a, None);
                self.put(b, E::Missing("become"));
                NEVER
            }
            K::Closure => self.closure(b, a, x, want),
            K::Wild | K::Infer => self.var(),
            _ => self.fail(b, a, x, "an expression that is not supported"),
        }
    }
    /// `Try::Output` or `Try::Residual`.
    fn try_part(&self, residual: bool) -> Option<u32> {
        self.items(self.lang.Try).find(|&m| {
            let m = self.r.defs[m as usize];
            m.kind == K::TypeAlias && (self.r.s.names.get(m.name) == "Residual") == residual
        })
    }
    /// The body of a loop.
    fn unit(&mut self, b: &mut Body, a: u32, x: u32) {
        let t = self.expr(b, a, x, Some(UNIT));
        // `for .. { mem::zeroed() }`
        if self.is_var(t) {
            self.unify(t, UNIT);
        }
    }
    fn enter(&mut self, b: &mut Body, label: u64, ty: Option<Ty>) -> u32 {
        b.labels += 1;
        b.loops.push(Loop { label, ty, broken: false, id: b.labels, ids: vec![] });
        b.labels
    }
    fn joined(&mut self, b: &mut Body, one: Option<Ty>, u: Ty, v: Ty, _: Option<Ty>) -> Ty {
        if self.shallow(u) == NEVER && self.shallow(v) == NEVER {
            b.diverges = true;
            return NEVER;
        }
        one.unwrap_or(UNIT)
    }
    fn trait_of(&self, method: u32) -> u32 {
        self.r.defs[method as usize].parent
    }
    /// A label by its name and the macro that wrote it, or 0.
    fn label(&self, a: u32, label: u32) -> u64 {
        let t = &self.r.ast(a).tokens;
        let Some(tok) = label.checked_sub(1) else { return 0 };
        (t.from(tok) as u64) << 32 | (t.data[tok as usize] + 1) as u64
    }
    /// The loop, or with `blocks` also the block, that a `break` or `continue` with a label is about.
    fn labeled(&self, b: &Body, mut label: u64, blocks: bool) -> Option<usize> {
        if label == 0 {
            return b.loops.iter().rposition(|l| l.label & 1 << 31 == 0);
        }
        loop {
            let at = b.loops.iter().rposition(|l| (blocks || l.label & 1 << 31 == 0) && l.label & !(1 << 31) == label);
            if at.is_some() {
                return at;
            }
            // A macro that is defined inside of the loop sees its label.
            let (_, under) = self.r.s.written_by((label >> 32) as u32)?;
            label = label as u32 as u64 | (under as u64) << 32;
        }
    }
    /// For an operator on numbers of which at least one is behind a reference: the type of its result.
    /// Makes both the same, unless it is a shift.
    fn numbers_behind(&mut self, t: Ty, u: Ty, shift: bool) -> Option<Ty> {
        let behind = |s: &Self, t: Ty| match s.kind(t) {
            Kind::Ref(_, x) => x,
            _ => t,
        };
        let (x, y) = (behind(self, t), behind(self, u));
        let is_number = |s: &Self, t: Ty| s.is_simple(t) && !matches!(s.kind(t), Kind::Ptr(..) | Kind::Error);
        ((x != t || y != u) && is_number(self, x) && is_number(self, y) && (shift || self.unify(x, y))).then_some(x)
    }
    /// Whether operators on it are built in.
    fn is_simple(&self, t: Ty) -> bool {
        match self.kind(t) {
            Kind::Prim(p) => p != 2,
            Kind::Var(v) => self.var_kind(v) != VarKind::Any,
            Kind::Error | Kind::Ptr(..) => true,
            Kind::Never => false,
            _ => false,
        }
    }
    fn assign(&mut self, b: &mut Body, a: u32, to: u32, from: u32) {
        let ast = self.r.ast(a);
        let mut m = ast.nodes[to as usize];
        while m.kind == K::Paren && !self.is_rest(a, m.a) {
            m = ast.nodes[m.a as usize];
        }
        // `(a, b) = c`
        if matches!(m.kind, K::TupleExpr | K::ArrayExpr | K::StructExpr | K::Paren) || (m.kind == K::Call && !matches!(ast.nodes[m.a as usize].kind, K::Method))
        {
            let (t, id) = self.child(b, a, from, None);
            let mut out = vec![];
            let p = self.destructure(b, a, to, t, &mut out);
            let mut all = vec![Stmt::Let(p, Some(id), None)];
            all.extend(out);
            self.put(b, E::Block(all.into(), None));
            return;
        }
        let (t, left) = self.child(b, a, to, None);
        self.coerced(b, a, from, t);
        self.put(b, E::Assign(left, b.out));
    }
    /// The text that an expression is, as from a macro.
    fn text_behind(&self, b: &Body, x: Id) -> Option<String> {
        match &b.tree.exprs[x as usize].e {
            E::Str(s) => String::from_utf8(s.to_vec()).ok(),
            E::Block(list, Some(y)) if list.is_empty() => self.text_behind(b, *y),
            _ => None,
        }
    }
    /// Whether it is `..` by itself.
    fn is_rest(&self, a: u32, x: u32) -> bool {
        let n = self.r.ast(a).nodes[x as usize];
        n.kind == K::Range && n.a == 0 && n.b == 0
    }
    /// `a` in `a = b` as a pattern, whose parts are then assigned by `out`.
    fn destructure(&mut self, b: &mut Body, a: u32, x: u32, t: Ty, out: &mut Vec<Stmt>) -> Pid {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let t = self.known(t);
        match n.kind {
            K::Wild | K::Infer => self.pat(b, P::Wild, t),
            K::Path if ast.tokens.data[n.tok as usize] == kw::underscore_ => self.pat(b, P::Wild, t),
            // `(..)`
            K::Paren if self.is_rest(a, n.a) => self.pat(b, P::Wild, t),
            K::Paren => self.destructure(b, a, n.a, t, out),
            K::TupleExpr => {
                let types = if let Kind::Tuple(l) = self.t.kind(t) { self.t.get(l).to_vec() } else { vec![] };
                let list = ast.list(n.a);
                let rest = list.iter().position(|&y| ast.nodes[y as usize].kind == K::Range);
                let mut all = vec![];
                for (k, &y) in list.iter().enumerate() {
                    let at = match rest {
                        Some(r) if k == r => continue,
                        Some(r) if k > r => (types.len() + k).wrapping_sub(list.len()),
                        _ => k,
                    };
                    let t = types.get(at).copied().unwrap_or(ERROR);
                    all.push((at as u32, self.destructure(b, a, y, t, out)));
                }
                self.pat(b, P::Tuple(all), t)
            }
            K::ArrayExpr => {
                let one = if let Kind::Array(t, _) | Kind::Slice(t) = self.t.kind(t) { t } else { ERROR };
                let (mut before, mut rest, mut after) = (vec![], None, vec![]);
                for &y in ast.list(n.a) {
                    if self.is_rest(a, y) {
                        rest = Some(self.pat(b, P::Wild, ERROR));
                        continue;
                    }
                    let p = self.destructure(b, a, y, one, out);
                    if rest.is_some() { after.push(p) } else { before.push(p) }
                }
                self.pat(b, P::Slice(before, rest, after), t)
            }
            K::Call | K::StructExpr => {
                let Some((d, _)) = self.constructor(b, a, n.a) else { return self.pat(b, P::Wild, t) };
                let Kind::Adt(_, args) = self.t.kind(t) else { return self.pat(b, P::Wild, t) };
                let fields = self.fields(d);
                let mut all = vec![];
                let list = ast.list(n.b);
                let rest = list.iter().position(|&y| self.is_rest(a, y));
                for (k, &y) in list.iter().enumerate() {
                    let m = ast.nodes[y as usize];
                    if m.kind == K::Base || rest == Some(k) {
                        continue;
                    }
                    let at = match (n.kind, rest) {
                        (K::Call, Some(r)) if k > r => Some((fields.len() + k).wrapping_sub(list.len())),
                        (K::Call, _) => Some(k),
                        _ => fields.iter().position(|f| f.name == self.field_name(a, m.tok)),
                    };
                    let Some(f) = at.and_then(|k| fields.get(k)) else { continue };
                    let t = self.instantiate(f.ty, args);
                    let p = if n.kind == K::Call {
                        self.destructure(b, a, y, t, out)
                    } else if m.a != 0 {
                        self.destructure(b, a, m.a, t, out)
                    } else {
                        // `Foo { name }`
                        let u = self.named(b, a, y, self.r.at(a, y));
                        self.put_apart(b, u, t, out)
                    };
                    all.push((at.unwrap() as u32, p));
                }
                self.pat(b, P::Adt(d, all), t)
            }
            _ => {
                let u = self.expr(b, a, x, None);
                self.put_apart(b, u, t, out)
            }
        }
    }
    /// A pattern for a value of type `t` that `out` then assigns to the last expression, a place of
    /// type `u`.
    fn put_apart(&mut self, b: &mut Body, u: Ty, t: Ty, out: &mut Vec<Stmt>) -> Pid {
        let to = b.out;
        // A local of its own in between.
        let l = u32::MAX - b.tree.pats.len() as u32;
        let from = self.put_ty(b, E::Local(l), t);
        b.tree.locals.push((l, t));
        self.coerce_at(b, from, t, u);
        out.push(Stmt::Expr(self.put_ty(b, E::Assign(to, from), UNIT)));
        self.pat(b, P::Bind(l, By::Value, None), t)
    }
    /// The operator at the start of `+=`.
    fn op_kind(&self, a: u32, tok: u32) -> K {
        match self.r.ast(a).tokens.kind[tok as usize] {
            b'+' => K::Add,
            b'-' => K::Sub,
            b'*' => K::Mul,
            b'/' => K::Div,
            b'%' => K::Rem,
            b'&' => K::BitAnd,
            b'|' => K::BitOr,
            b'^' => K::BitXor,
            b'<' => K::Shl,
            _ => K::Shr,
        }
    }
    fn op_trait(&self, k: K, assign: bool) -> u32 {
        let l = &self.lang;
        let (x, y) = match k {
            K::Add => (l.add, l.add_assign),
            K::Sub => (l.sub, l.sub_assign),
            K::Mul => (l.mul, l.mul_assign),
            K::Div => (l.div, l.div_assign),
            K::Rem => (l.rem, l.rem_assign),
            K::BitAnd => (l.bitand, l.bitand_assign),
            K::BitOr => (l.bitor, l.bitor_assign),
            K::BitXor => (l.bitxor, l.bitxor_assign),
            K::Shl => (l.shl, l.shl_assign),
            _ => (l.shr, l.shr_assign),
        };
        if assign { y } else { x }
    }
    fn binary(&mut self, b: &mut Body, a: u32, x: u32, k: K) -> Ty {
        let n = self.r.ast(a).nodes[x as usize];
        let (t, left) = self.child(b, a, n.a, None);
        let t = self.known(t);
        let shift = matches!(k, K::Shl | K::Shr);
        let (u, right) = self.child(b, a, n.b, if shift || !self.is_simple(t) { None } else { Some(t) });
        let (t, u) = (self.known(t), self.known(u));
        self.put(b, E::Bin(k, left, right));
        if t == ERROR || u == ERROR {
            return ERROR;
        }
        let mut u = u;
        if t == NEVER || u == NEVER {
            if t == NEVER || self.is_simple(t) || matches!(self.kind(t), Kind::Var(_)) {
                return NEVER;
            }
            // The result is what the operator of `t` gives, whatever the other side would be.
            let v = self.var();
            self.coerce_at(b, right, u, v);
            u = v;
        }
        if self.is_simple(t) && self.is_simple(u) {
            if !shift && !self.unify(t, u) {
                if std::env::var_os("FTL_TYPES").is_some() {
                    eprintln!("operator on {} and {}", self.show(t), self.show(u));
                }
                return self.fail(b, a, x, "an operator on different types");
            }
            return t;
        }
        let d = self.op_trait(k, false);
        let method = self.items(d).find(|&m| self.r.defs[m as usize].kind == K::Fn).unwrap_or(0);
        // References to numbers are inferred as the numbers are: `1 << &b` is of the type of `1`.
        let number = self.numbers_behind(t, u, shift);
        if let Some(out) = self.operator(d, t, Some(u)) {
            if let Some(n) = number {
                self.unify(out, n);
            }
            self.progress();
            let f = self.function(b, method, &[t, u]);
            self.put(b, E::Call(f, [left, right].into()));
            return out;
        }
        // The right side may have to become what the only impl takes, as in `string + &other`.
        let v = self.var();
        if let Some(r) = self.operator(d, t, Some(v)) {
            self.progress();
            if self.coerce_at(b, right, u, v) {
                let f = self.function(b, method, &[t, v]);
                self.put(b, E::Call(f, [left, right].into()));
                return r;
            }
        }
        self.fail(b, a, x, "no such operator")
    }
    /// Whether it is an array or slice of structs, also behind references.
    fn has_adt_elements(&mut self, t: Ty) -> bool {
        let mut t = self.known(t);
        while let Kind::Ref(_, u) = self.t.kind(t) {
            t = self.known(u);
        }
        let (Kind::Array(u, _) | Kind::Slice(u)) = self.t.kind(t) else { return false };
        let u = self.known(u);
        matches!(self.t.kind(u), Kind::Adt(..))
    }
    fn range(&mut self, b: &mut Body, a: u32, x: u32, want: Option<Ty>) -> Ty {
        let n = self.r.ast(a).nodes[x as usize];
        let l = &self.lang;
        let d = match (n.kind == K::RangeInclusive, n.a != 0, n.b != 0) {
            (false, true, true) => l.Range,
            (false, true, false) => l.RangeFrom,
            (false, false, true) => l.RangeTo,
            (false, false, false) => l.RangeFull,
            (true, true, _) => l.RangeInclusive,
            (true, false, _) => l.RangeToInclusive,
        };
        let w = match want.map(|w| self.kind(w)) {
            Some(Kind::Adt(e, l)) if d == e && l.1 == 1 => Some(self.t.at(l, 0)),
            _ => None,
        };
        let mut one = None;
        let (mut ids, mut fields) = (vec![], vec![]);
        for y in [n.a, n.b] {
            if y != 0 {
                let (t, id) = self.child(b, a, y, w.or(one));
                if !self.join(b, &mut one, &mut ids, id, t, w) {
                    self.fail(b, a, x, "a range of different types");
                }
                fields.push((fields.len() as u32, id));
            }
        }
        if n.kind == K::RangeInclusive && n.a != 0 {
            // Whether it is exhausted.
            fields.push((2, self.put_ty(b, E::Int(0.into()), BOOL)));
        }
        self.put(b, E::Adt(d, fields.into(), None));
        let args = match one {
            Some(t) => self.t.list(&[t]),
            None => EMPTY,
        };
        self.t.make(Kind::Adt(d, args))
    }
    /// What a `for` loop over `t` gives, the iterator, and its `next`.
    fn iterate(&mut self, b: &mut Body, a: u32, x: u32, t: Ty, of: Id) -> (Ty, Id, Ty) {
        if t == ERROR {
            return (ERROR, of, ERROR);
        }
        let tr = self.trait_of(self.lang.into_iter);
        let args = self.t.list(&[t]);
        if self.holds(Need::Trait(tr, args), 0) == Tri::No {
            self.fail(b, a, x, "this is not an iterator");
            return (ERROR, of, ERROR);
        }
        let it = self.lang.iterator;
        let Some(iter) = self.items(tr).filter(|&m| self.r.defs[m as usize].kind == K::TypeAlias).last() else { return (ERROR, of, ERROR) };
        let Some(item) = self.items(it).find(|&m| self.r.defs[m as usize].kind == K::TypeAlias) else { return (ERROR, of, ERROR) };
        let p = self.t.make(Kind::Assoc(iter, args));
        let i = self.normalize(p);
        let f = self.function(b, self.lang.into_iter, &[t]);
        let of = self.put_ty(b, E::Call(f, [of].into()), i);
        let args = self.t.list(&[i]);
        let next = self.t.make(Kind::FnDef(self.lang.next, args));
        let p = self.t.make(Kind::Assoc(item, args));
        (self.normalize(p), of, next)
    }
    fn block_expr(&mut self, b: &mut Body, a: u32, x: u32, want: Option<Ty>) -> Ty {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let t = &ast.tokens;
        // `b` is the token before the block, or 0; at the start of a tree 0 is a token too.
        let before = n.b as usize;
        let has = before != 0
            || match n.tok {
                1 => t.kind[0] == IDENT && [kw::unsafe_, kw::const_, kw::async_, kw::try_].contains(&t.data[0]),
                // `'a: {` and `async move {`, but not the body of `'a: loop {`.
                2 => t.kind[0] == LIFETIME || (t.kind[0] == IDENT && t.data[0] == kw::async_ && t.kind[1] == IDENT),
                _ => false,
            };
        if has && t.kind[before] == LIFETIME {
            let id = self.enter(b, self.label(a, n.b + 1) | 1 << 31, want.filter(|w| !self.is_var(*w)));
            let d = b.diverges;
            let u = self.block(b, a, n.a, want);
            self.note_edition(b, a, n.tok);
            let mut l = b.loops.pop().unwrap();
            if !l.broken {
                return u;
            }
            b.diverges = d;
            let mut one = l.ty.or(Some(UNIT));
            b.tree.exprs[b.out as usize].ty = u;
            let inner = b.out;
            if !self.join(b, &mut one, &mut l.ids, inner, u, None) {
                self.fail(b, a, x, "`break` with another type");
            }
            self.put(b, E::Labeled(id, inner));
            return one.unwrap();
        }
        let is_move = has && t.kind[before + 1] == IDENT && t.data[before + 1] == kw::move_;
        let is = |w: u32| has && t.kind[before] == IDENT && t.data[before] == w;
        if is(kw::async_) || is(kw::try_) {
            let v = match want {
                Some(w) if is(kw::try_) => w,
                _ => self.var(),
            };
            let (ret, d) = (b.ret.replace(v), b.diverges);
            let loops = std::mem::take(&mut b.loops);
            b.labels += 1;
            let label = b.labels;
            let outer = b.in_try;
            b.in_try = is(kw::try_).then_some(label);
            b.diverges &= is(kw::try_);
            let u = self.block(b, a, n.a, None);
            self.note_edition(b, a, n.tok);
            b.in_try = outer;
            let inner = b.out;
            b.tree.exprs[inner as usize].ty = u;
            if is(kw::async_) {
                self.coerce(u, v);
            } else if let Some(out) = self.try_part(false) {
                let args = self.t.list(&[v]);
                let u = if self.shallow(u) == NEVER { UNIT } else { u };
                self.i.pending.push(Need::Equal(out, args, u));
                let f = self.function(b, self.method_of(self.lang.Try, "from_output"), &[v]);
                let done = self.put_ty(b, E::Call(f, [inner].into()), v);
                self.put(b, E::Labeled(label, done));
            }
            b.ret = ret;
            b.diverges = d;
            b.loops = loops;
            if is(kw::async_) {
                let id = self.closures.len() as u32;
                self.closures.push(Closure {
                    owner: b.owner,
                    tree: b.tree.number,
                    params: EMPTY,
                    ret: v,
                    pats: vec![],
                    body: b.out,
                    is_move,
                    edition: self.edition(b, a, n.tok),
                    future: Future::Block,
                });
                self.put(b, E::Closure(id));
                let around = self.identity(b.owner);
                return self.t.make(Kind::Closure(id, around));
            }
            return v;
        }
        let t = self.block(b, a, n.a, want);
        self.note_edition(b, a, n.tok);
        if is(kw::const_) {
            let x = b.out;
            b.tree.exprs[x as usize].ty = t;
            self.put(b, E::Ahead(x));
        }
        t
    }
    /// The edition of a token, which differs from the crate's if a macro wrote it.
    fn edition(&self, b: &Body, a: u32, tok: u32) -> u32 {
        self.r.s.edition_at(self.r.defs[b.owner as usize].krate as usize, a, tok)
    }
    /// Notes the edition of the block or `if` that was just made.
    fn note_edition(&self, b: &mut Body, a: u32, tok: u32) {
        let edition = self.edition(b, a, tok);
        if edition != self.r.s.crates[self.r.defs[b.owner as usize].krate as usize].unit.edition {
            b.tree.editions.push((b.out, edition));
        }
    }
    fn field(&mut self, b: &mut Body, a: u32, x: u32) -> Ty {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let (t, id) = self.child(b, a, n.a, None);
        let mut t = self.known(t);
        let whole = t;
        let mut name = self.field_name(a, n.tok);
        if n.b != 0 {
            // One half of the number in `x.0.1`.
            let half = self.text(a, n.tok).split('.').nth(n.b as usize - 1).and_then(number).unwrap_or(0);
            name = u32::MAX - half as u32;
        }
        let mut private = None;
        for _ in 0..12 {
            match self.t.kind(t) {
                Kind::Error => return ERROR,
                Kind::Var(_) => return self.fail(b, a, x, "the type before `.` is not known"),
                Kind::Tuple(l) if u32::MAX - name < l.1 => {
                    self.put(b, E::Field(id, u32::MAX - name));
                    return self.t.at(l, (u32::MAX - name) as usize);
                }
                Kind::Adt(d, args) if self.r.defs[d as usize].kind != K::Enum => {
                    let fields = self.fields(d);
                    if let Some(k) = fields.iter().position(|f| f.name == name) {
                        let (d, f) = (self.r.defs[d as usize], &fields[k]);
                        if private.is_none() {
                            self.put(b, E::Field(id, k as u32));
                        }
                        if self.r.can_see(d.ast, f.vis, d.within, b.scope) {
                            self.put(b, E::Field(id, k as u32));
                            return self.instantiate(f.ty, args);
                        }
                        private = Some(self.instantiate(f.ty, args));
                    }
                }
                _ => {}
            }
            // One that is private stays as it is unless something behind it has the name.
            if private.is_some() && self.deref(t).is_none() {
                break;
            }
            match self.deref_at(b, id, t) {
                Some(u) => t = self.known(u),
                None => break,
            }
        }
        // Macros may see fields of their own crate.
        if let Some(t) = private {
            return t;
        }
        if self.shallow(whole) == ERROR {
            return ERROR;
        }
        self.lacks_field(b, a, x, name, whole)
    }
    fn index_expr(&mut self, b: &mut Body, a: u32, x: u32) -> Ty {
        let n = self.r.ast(a).nodes[x as usize];
        let (t, id) = self.child(b, a, n.a, None);
        let (i, ix) = self.child(b, a, n.b, None);
        let i = self.known(i);
        let mut t = self.known(t);
        let by_ref = matches!(self.t.kind(i), Kind::Ref(..));
        let simple = matches!(self.t.kind(i), Kind::Prim(14)) || matches!(self.t.kind(i), Kind::Var(v) if self.var_kind(v) == VarKind::Int);
        for _ in 0..12 {
            match self.t.kind(t) {
                Kind::Error => return ERROR,
                Kind::Array(u, _) | Kind::Slice(u) if simple => {
                    self.unify(i, USIZE);
                    self.put(b, E::Index(id, ix));
                    return u;
                }
                Kind::Var(_) => break,
                _ => {}
            }
            let mut tries = vec![t];
            if let Kind::Array(u, _) = self.t.kind(t) {
                tries.push(self.t.make(Kind::Slice(u)));
            }
            let array = t;
            for t in tries {
                // The index may be a variable that only one impl decides.
                if let Some(u) = self.operator(self.lang.index, t, Some(i)) {
                    self.progress();
                    if t != array {
                        self.slice_at(b, id, true, array, t);
                    }
                    self.put(b, E::OverIndex(id, ix));
                    // Its place is the `[`.
                    b.tree.at.last_mut().unwrap().2 |= ftl_expand::BY_TOKEN;
                    return u;
                }
            }
            // `map[&key]` where `key` is a reference already, or `graph[&id]` where `id` is only a
            // pointer to the right thing: it becomes what the only impl takes.
            // A function becomes a pointer to it.
            let is_function = matches!(self.kind(i), Kind::FnDef(..) | Kind::Closure(..));
            if (by_ref || is_function) && matches!(self.t.kind(t), Kind::Adt(..)) {
                let v = self.var();
                let v = if is_function { v } else { self.t.make(Kind::Ref(false, v)) };
                if let Some(u) = self.operator(self.lang.index, t, Some(v)) {
                    self.progress();
                    if self.coerce_at(b, ix, i, v) {
                        // A `&mut T` as a `&T`
                        let (is, to) = (self.resolve(b.tree.exprs[ix as usize].ty), self.resolve(v));
                        if is != to {
                            self.wrap(b, ix, to, E::Coerce);
                        }
                        self.put(b, E::OverIndex(id, ix));
                        // Its place is the `[`.
                        b.tree.at.last_mut().unwrap().2 |= ftl_expand::BY_TOKEN;
                        return u;
                    }
                }
            }
            match self.deref_at(b, id, t) {
                Some(u) => t = self.known(u),
                None => break,
            }
        }
        if i == ERROR { ERROR } else { self.fail(b, a, x, "this cannot be indexed") }
    }
    fn struct_expr(&mut self, b: &mut Body, a: u32, x: u32, expected: Option<Ty>) -> Ty {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let Some((d, t)) = self.constructor(b, a, n.a) else { return self.fail(b, a, x, "no such struct") };
        let Kind::Adt(_, args) = self.kind(t) else { return ERROR };
        // They say what closures among the fields take.
        if let Kind::Adt(e, _) = self.kind(t) {
            self.need_bounds(e, args);
        }
        let fields = self.fields(d);
        // What the whole has to be tells about its fields, as for the arguments of a call.
        let mut hints = args;
        if let Some(w) = expected
            && !self.is_var(w)
            && self.t.has(t, INFER)
        {
            hints = self.probe(|s| {
                let vars = s.var_count();
                if !s.unify(t, w) {
                    return args;
                }
                let t = s.resolve(t);
                let Kind::Adt(_, new) = s.t.kind(t) else { return args };
                if s.var_count() == vars { new } else { args }
            });
        }
        let (mut all, mut base, mut open) = (vec![], None, false);
        for &y in ast.list(n.b) {
            let Some(y) = self.r.strip(a, y) else { continue };
            let m = ast.nodes[y as usize];
            if m.kind == K::Base {
                open = true;
                if m.a != 0 {
                    let u = self.expr(b, a, m.a, Some(t));
                    base = Some(b.out);
                    self.unify(u, t);
                }
                continue;
            }
            let name = self.field_name(a, m.tok);
            let at = fields.iter().position(|f| f.name == name);
            let want = match at {
                Some(k) => self.instantiate(fields[k].ty, args),
                None => self.lacks_field(b, a, y, name, t),
            };
            let hint = match at {
                Some(k) if hints != args => self.instantiate(fields[k].ty, hints),
                _ => want,
            };
            // `&Foo { value }` that becomes a `&Foo<dyn Trait>`.
            let hint = if let Kind::Dyn(..) = self.kind(hint) { want } else { hint };
            if m.a != 0 && hint == want {
                self.coerced(b, a, m.a, want);
            } else {
                // `Foo { name }` or `Foo { name: value }`
                let u = if m.a == 0 { self.named(b, a, y, self.r.at(a, y)) } else { self.expr(b, a, m.a, Some(hint)) };
                let open = hint == want || self.is_open(hint);
                let to = if !open && self.commit(|s| s.coerce(u, hint) && s.unify(hint, want)) { hint } else { want };
                let id = b.out;
                if !self.coerce_at(b, id, u, to) {
                    self.differ(b, a, if m.a == 0 { y } else { m.a }, u, to);
                }
            }
            all.push((at.unwrap_or(0) as u32, b.out));
        }
        if !open {
            self.all_fields(b, (a, x), d, &fields, &all);
        }
        self.put(b, E::Adt(d, all.into(), base));
        t
    }
    /// A name by itself as a value.
    fn named(&mut self, b: &mut Body, a: u32, x: u32, r: ftl_resolve::Res) -> Ty {
        let t = match r.to() {
            To::Local(l) => {
                self.put(b, E::Local(l));
                b.locals[l as usize]
            }
            To::Def(d) => self.item_value(b, a, x, d, &[]),
            To::Param(id) => {
                self.put(b, E::Param(self.params[id as usize]));
                self.const_param_ty(id)
            }
            To::SelfType(d)
                if let t = self.self_ty(d)
                    && let Kind::Adt(s, _) = self.kind(t) =>
            {
                self.value_of(b, s, t)
            }
            _ => {
                self.put(b, E::Missing("a name"));
                ERROR
            }
        };
        b.tree.exprs[b.out as usize].ty = t;
        t
    }
    /// What bounds say about a closure that is expected here: its parameters and result.
    fn closure_hint(&mut self, want: Ty) -> (Option<Ty>, Option<Ty>) {
        let want = self.shallow(want);
        let mut hint = (None, None);
        // What an `AsyncFn` gives is a future, of which nothing is known here.
        let calls = [self.lang.call, self.lang.call_mut, self.lang.fn_once, self.lang.async_fn, self.lang.async_fn_mut, self.lang.async_fn_once];
        match self.t.kind(want) {
            Kind::Var(_) => {
                let pending = self.i.pending.clone();
                for w in pending {
                    match w {
                        Need::Trait(d, l) if self.shallow(self.t.at(l, 0)) == want => {
                            if calls.contains(&d) {
                                hint.0 = Some(self.t.at(l, 1));
                                continue;
                            }
                            // A trait that needs one of them.
                            let b = self.elaborate(&Bounds { traits: vec![(d, l)], equal: vec![] });
                            for (d, l) in b.traits {
                                if calls.contains(&d) && hint.0.is_none() {
                                    hint.0 = Some(self.normalize(self.t.at(l, 1)));
                                }
                            }
                            for (d, _, t) in b.equal {
                                if d == self.lang.fn_once_output && hint.1.is_none() {
                                    hint.1 = Some(self.normalize(t));
                                }
                            }
                        }
                        Need::Equal(d, l, t) if d == self.lang.fn_once_output && self.shallow(self.t.at(l, 0)) == want => {
                            hint.1 = Some(t);
                            if hint.0.is_none() {
                                hint.0 = Some(self.t.at(l, 1));
                            }
                        }
                        _ => {}
                    }
                }
            }
            Kind::FnPtr(l, ..) => {
                let xs = self.t.get(l).to_vec();
                hint = (Some(self.t.tuple(&xs[..xs.len() - 1])), Some(xs[xs.len() - 1]));
            }
            Kind::Dyn(d, own, equal, _) if calls.contains(&d) => {
                hint.0 = Some(self.t.at(own, 0));
                // After `Send` and the like.
                let output = self.t.make(Kind::Name(self.lang.fn_once_output));
                hint.1 = self.t.get(equal).chunks(2).find(|p| p[0] == output).map(|p| p[1]);
            }
            Kind::Adt(_, l) if l.1 > 0 => return self.closure_hint(self.t.at(l, 0)),
            k @ Kind::Opaque(_, l) => {
                let b = self.alias_bounds(k);
                for &(d, m) in &b.traits {
                    if calls.contains(&d) {
                        let t = self.t.at(m, 1);
                        hint.0 = Some(self.instantiate(t, l));
                    }
                }
                for &(d, _, t) in &b.equal {
                    if d == self.lang.fn_once_output {
                        hint.1 = Some(self.instantiate(t, l));
                    }
                }
            }
            _ => {}
        }
        hint
    }
    fn closure(&mut self, b: &mut Body, a: u32, x: u32, want: Option<Ty>) -> Ty {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let l = ast.list(n.a);
        let hint = want.map_or((None, None), |w| self.closure_hint(w));
        let given = match hint.0.map(|t| self.kind(t)) {
            Some(Kind::Tuple(l)) => self.t.get(l).to_vec(),
            _ => vec![],
        };
        let cx = self.here(b);
        let mut params = vec![];
        for (k, &p) in ast.list(l[0]).iter().enumerate() {
            let Some(p) = self.r.strip(a, p) else { continue };
            let ty = ast.nodes[p as usize].b;
            let t = if ty != 0 {
                let t = self.ty(cx, a, ty);
                let t = self.normalize(t);
                if let Some(&g) = given.get(k) {
                    self.commit(|s| s.unify(t, g));
                }
                t
            } else {
                given.get(k).copied().unwrap_or_else(|| self.var())
            };
            params.push(t);
        }
        let ret = if l[1] != 0 {
            let t = self.ty(cx, a, l[1]);
            let t = self.normalize(t);
            if let Some(h) = hint.1
                && l[3] & qual::ASYNC == 0
            {
                self.commit(|s| s.unify(t, h));
            }
            t
        } else {
            hint.1.unwrap_or_else(|| self.var())
        };
        let is_async = l[3] & qual::ASYNC != 0;
        let list = self.t.list(&params);
        let id = self.closures.len() as u32;
        let around = self.identity(b.owner);
        let is_move = l[3] & qual::MOVE != 0;
        let edition = self.edition(b, a, n.tok);
        let inner = if is_async && l[1] == 0 { self.var() } else { ret };
        let mut shown = ret;
        if is_async {
            // What it gives has the parameters and the body.
            shown = self.t.make(Kind::Closure(id + 1, around));
        }
        self.closures.push(Closure {
            owner: b.owner,
            tree: b.tree.number,
            params: list,
            ret: shown,
            pats: vec![],
            body: 0,
            is_move,
            edition,
            future: Future::No,
        });
        if is_async {
            self.closures.push(Closure {
                owner: b.owner,
                tree: b.tree.number,
                params: EMPTY,
                ret: inner,
                pats: vec![],
                body: 0,
                is_move,
                edition,
                future: Future::Closure(id),
            });
        }
        let t = self.t.make(Kind::Closure(id, around));
        // The bounds may tell more once they know that it is a closure.
        let pats = self.params(b, a, l[0], &params);
        let outer_try = b.in_try.take();
        let (outer, d) = (b.ret.replace(inner), b.diverges);
        let loops = std::mem::take(&mut b.loops);
        b.diverges = false;
        self.coerced(b, a, l[2], inner);
        (self.closures[id as usize].pats, self.closures[id as usize].body) = (pats, b.out);
        b.in_try = outer_try;
        if is_async {
            let k = &mut self.closures;
            (k[id as usize + 1].pats, k[id as usize + 1].body) = (k[id as usize].pats.clone(), b.out);
            if l[1] == 0 {
                self.unify(ret, shown);
            }
        }
        self.put(b, E::Closure(id));
        b.ret = outer;
        b.diverges = d;
        b.loops = loops;
        t
    }
    fn macro_call(&mut self, b: &mut Body, a: u32, x: u32, want: Option<Ty>) -> Ty {
        let inside = self.r.s.inside.get(&(a, x)).copied();
        if let Some(c) = inside
            && self.r.s.read_as[c as usize] != As::Exprs
        {
            let root = self.r.ast(c).root;
            if self.r.s.read_as[c as usize] == As::Statements {
                let Some(root) = self.r.strip(c, root) else {
                    self.put(b, E::Tuple([].into()));
                    return UNIT;
                };
                return self.block(b, c, self.r.ast(c).nodes[root as usize].a, want);
            }
            return self.expr(b, c, root, want);
        }
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        // The name before `!`.
        let name = ast.tokens.data[n.b as usize - 2];
        let name = self.r.s.built_in_as(self.r.defs[b.owner as usize].krate as usize, name).unwrap_or(name);
        let name = self.r.s.names.get(name).to_string();
        let mut ids = vec![];
        if let Some(c) = inside {
            let inner = self.r.ast(c);
            for (k, &y) in inner.list(inner.nodes[inner.root as usize].a).iter().enumerate() {
                let e = inner.nodes[y as usize];
                let (y, label) = if e.kind == K::Assign { (e.b, inner.tokens.data[inner.nodes[e.a as usize].tok as usize]) } else { (y, 0) };
                if name.ends_with("assert") && k == 0 {
                    // It is `!x` that has to be a `bool`, so `x` may be a reference to one.
                    let t = self.expr(b, c, y, Some(BOOL));
                    let id = b.out;
                    if let Kind::Ref(_, x) = self.kind(t)
                        && self.shallow(x) == BOOL
                    {
                        self.put_ty(b, E::Deref(id), BOOL);
                    } else if !self.coerce_at(b, id, t, BOOL) {
                        self.differ(b, c, y, t, BOOL);
                    }
                } else {
                    self.expr(b, c, y, None);
                }
                ids.push((label, b.out, (c, y)));
            }
        }
        let str = self.reference(false, STR);
        match name.as_str() {
            "format_args" | "format_args_nl" | "const_format_args" => self.format(b, a, x, &ids, "", name == "format_args_nl"),
            "panic" | "unreachable" | "compile_error" => {
                b.diverges = true;
                self.panic_with(b, a, x, &ids, &name);
                NEVER
            }
            "assert" => {
                let mut no = None;
                if ids.len() > 1 {
                    no = Some(self.panic_with(b, a, x, &ids[1..], &name));
                } else if let Some(c) = inside {
                    let t = &self.r.ast(c).tokens;
                    let mut end = 0;
                    while t.kind[end] != ftl_syntax::lex::EOF && (t.kind[end] != b',' || ids.len() == 1 && t.kind[end + 1] != ftl_syntax::lex::EOF) {
                        end = if matches!(t.kind[end], b'(' | b'[' | b'{') { t.data[end] as usize } else { end } + 1;
                    }
                    let text = format!("assertion failed: {}", self.r.s.written(c, 0..end));
                    let message = self.put_ty(b, E::Str(text.into_bytes().into()), str);
                    no = Some(self.put_ty(b, E::Panic(Some(message)), NEVER));
                }
                let no = no.unwrap_or_else(|| self.put_ty(b, E::Panic(None), NEVER));
                let yes = self.put_ty(b, E::Tuple([].into()), UNIT);
                if let Some(on) = ids.first() {
                    self.put(b, E::If(on.1, yes, Some(no)));
                }
                UNIT
            }
            "global_asm" => UNIT,
            "asm" | "naked_asm" => {
                let t = &ast.tokens;
                let end = t.data[n.b as usize] as usize;
                let noreturn = (n.b as usize..end).any(|k| t.kind[k] == IDENT && self.r.s.names.get(t.data[k]) == "noreturn");
                let krate = self.r.defs[b.owner as usize].krate as usize;
                if let Some(asm) = self.r.s.asm(krate, t, n.b as usize + 1..end) {
                    let mut next = ids.iter().map(|i| i.1);
                    let mut lines: Vec<String> = vec![];
                    for l in asm.lines {
                        lines.push(match l {
                            Line::Written(s) => String::from_utf8_lossy(&crate::format::unescape(&s)).into_owned(),
                            Line::Text(s) => s,
                            Line::Expr(_) => match next.next().map(|x| self.text_behind(b, x)) {
                                Some(Some(s)) => s,
                                _ => {
                                    self.put(b, E::Missing("this template of `asm!`"));
                                    return UNIT;
                                }
                            },
                        });
                    }
                    let ops = asm.operands.into_iter().map(|o| AsmOperand {
                        role: o.role,
                        reg: o.reg.into(),
                        name: o.name.map(Into::into),
                        late: o.late,
                        input: o.input.and_then(|_| next.next()),
                        output: o.output.and_then(|_| next.next()),
                    });
                    let ops = ops.collect();
                    let asm = Asm { text: lines.join("\n"), options: asm.options, naked: name == "naked_asm" };
                    self.put(b, E::Asm(Rc::new(asm), ops));
                } else {
                    self.put(b, E::Missing("this form of `asm!`"));
                }
                if noreturn || name == "naked_asm" { NEVER } else { UNIT }
            }
            "include_str" | "include_bytes" if let Some(Err(path)) = self.r.s.included(self.r.defs[b.owner as usize].krate as usize, a, x) => {
                let what = format!("the included file `{}` cannot be read", path.display());
                self.fail(b, a, x, what)
            }
            "concat" | "stringify" | "file" | "module_path" | "env" | "include_str" => {
                let e = match self.text_value(b, a, x) {
                    Some(s) => E::Str(s.into_bytes().into()),
                    None => E::Missing("text from a macro"),
                };
                self.put(b, e);
                str
            }
            "line" | "column" => {
                let (line, column) = self.r.s.line_column(a, x);
                self.put(b, E::Int((if name == "line" { line } else { column } as u128).into()));
                U32
            }
            "cfg" => {
                let krate = self.r.defs[b.owner as usize].krate as usize;
                let yes = self.r.s.holds(krate, &ast.tokens, &mut (n.b as usize + 1));
                self.put(b, E::Int((yes as u128).into()));
                BOOL
            }
            "option_env" => {
                let l = self.t.list(&[str]);
                let t = self.t.make(Kind::Adt(self.r.defs[self.lang.None as usize].parent, l));
                match self.text_value(b, a, x) {
                    Some(s) => {
                        let s = self.put_ty(b, E::Str(s.into_bytes().into()), str);
                        self.put(b, E::Adt(self.lang.None + 1, [(0, s)].into(), None));
                    }
                    None => {
                        self.put(b, E::Adt(self.lang.None, [].into(), None));
                    }
                }
                t
            }
            "include_bytes" if let Some(Ok(v)) = self.r.s.included(self.r.defs[b.owner as usize].krate as usize, a, x) => {
                let len = self.t.make(Kind::Const(v.len() as u64));
                let t = self.t.make(Kind::Array(U8, len));
                self.put(b, E::Bytes(v.into()));
                self.reference(false, t)
            }
            "include_bytes" | "concat_bytes" => {
                let t = self.t.make(Kind::Array(U8, UNKNOWN));
                self.reference(false, t)
            }
            _ => self.fail(b, a, x, "a macro that is not supported"),
        }
    }
}

/// How a value becomes one of another type.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    Never,
    Deref,
    OverDeref,
    Ref(bool),
    Coerce,
}

impl Cx<'_> {
    fn literal_value(&mut self, a: u32, tok: u32) -> E {
        let t = &self.r.ast(a).tokens;
        if t.kind[tok as usize] == IDENT {
            return E::Int(((t.data[tok as usize] == kw::true_) as u128).into());
        }
        let s = self.text(a, tok);
        if t.kind[tok as usize] == NUMBER {
            let clean = s.replace('_', "");
            let hex = ["0x", "0b", "0o"].iter().any(|p| clean.starts_with(p));
            let float = t.data[tok as usize] != 0 || (!hex && clean.contains(['.', 'e', 'E']) && !clean.ends_with("size")) || (!hex && clean.contains('f'));
            if float {
                let end = clean.find('f').unwrap_or(clean.len());
                return E::Float(clean[..end].into());
            }
            return wide_number(&clean).map_or(E::Missing("a number"), |n| E::Int(n.into()));
        }
        let v = format::unescape(s);
        match s.as_bytes() {
            [b'\'', ..] => E::Int((std::str::from_utf8(&v).ok().and_then(|s| s.chars().next()).unwrap_or('\0') as u128).into()),
            [b'b', b'\'', ..] => E::Int((v.first().copied().unwrap_or(0) as u128).into()),
            [b'b', ..] => E::Bytes(v.into()),
            [b'c', ..] => E::CStr([&v[..], &[0]].concat().into()),
            _ => E::Str(v.into()),
        }
    }
    /// The fields in `offset_of!(T, a.b)`, which are the last tokens in its brackets.
    fn offset_steps(&mut self, b: &mut Body, a: u32, open: u32, t: Ty) -> Vec<u32> {
        let ast = self.r.ast(a);
        let k = &ast.tokens;
        let end = k.data[open as usize] as usize;
        let mut from = end;
        // They come from `$fields:expr`, which puts more than one token in a group.
        while matches!(k.kind[from - 1], IDENT | NUMBER | b'.' | GROUP | END_GROUP) {
            from -= 1;
        }
        let mut names = vec![];
        for p in from..end {
            match k.kind[p] {
                IDENT => names.push(k.data[p]),
                NUMBER => {
                    let text = ftl_expand::rules::text_of(&self.r.s.text, k.start[p]);
                    names.extend(text.split('.').filter_map(|s| s.parse::<u32>().ok()).map(|n| u32::MAX - n));
                }
                _ => {}
            }
        }
        let (mut t, mut variant, mut out) = (self.known(t), None, vec![]);
        if names.is_empty() {
            self.fail(b, a, open, "which field `offset_of` is about");
        }
        for name in names {
            let (d, args) = match self.kind(t) {
                Kind::Tuple(l) if u32::MAX - name < l.1 => {
                    out.push(u32::MAX - name);
                    t = self.t.at(l, (u32::MAX - name) as usize);
                    continue;
                }
                Kind::Adt(d, l) => (d, l),
                _ => {
                    self.fail(b, a, open, "no such field");
                    return out;
                }
            };
            if self.r.defs[d as usize].kind == K::Enum && variant.is_none() {
                let all: Vec<u32> = self.items(d).filter(|&v| self.r.defs[v as usize].kind == K::Variant).collect();
                variant = all.iter().position(|&v| self.r.defs[v as usize].name == name).map(|k| (k as u32, all[k]));
                continue;
            }
            let of = variant.map_or(d, |v| v.1);
            let fields = self.fields(of);
            let Some(k) = fields.iter().position(|f| f.name == name) else {
                self.fail(b, a, open, "no such field");
                return out;
            };
            out.push(variant.map_or(0, |v| (v.0 + 1) << 16) | k as u32);
            variant = None;
            t = self.instantiate(fields[k].ty, args);
        }
        out
    }
    /// The text that `concat!`, `stringify!` and others stand for.
    fn text_value(&self, b: &Body, a: u32, x: u32) -> Option<String> {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        if n.kind == K::Literal {
            let s = self.text(a, n.tok);
            return Some(match ast.tokens.kind[n.tok as usize] {
                NUMBER | IDENT => {
                    if ast.tokens.kind[n.tok as usize] == IDENT {
                        self.r.s.names.get(ast.tokens.data[n.tok as usize]).into()
                    } else {
                        ftl_syntax::lex::plain_number(s)
                    }
                }
                _ => String::from_utf8(format::unescape(s)).ok()?,
            });
        }
        if n.kind == K::Paren {
            return self.text_value(b, a, n.a);
        }
        if n.kind == K::Neg {
            return Some(format!("-{}", self.text_value(b, a, n.a)?));
        }
        if n.kind != K::MacroCall {
            return None;
        }
        let inside = self.r.s.inside.get(&(a, x)).copied();
        if let Some(c) = inside
            && self.r.s.read_as[c as usize] != As::Exprs
        {
            return self.text_value(b, c, self.r.ast(c).root);
        }
        let krate = self.r.defs[b.owner as usize].krate as usize;
        let t = &ast.tokens;
        let name = t.data[n.b as usize - 2];
        match self.r.s.names.get(self.r.s.built_in_as(krate, name).unwrap_or(name)) {
            "concat" => {
                let c = inside?;
                let inner = self.r.ast(c);
                inner.list(inner.nodes[inner.root as usize].a).iter().map(|&y| self.text_value(b, c, y)).collect()
            }
            "stringify" => Some(self.r.s.stringified(a, n.b as usize + 1..t.data[n.b as usize] as usize)),
            "file" => Some(self.r.s.place_of(a, x).0),
            "module_path" => {
                let mut path = self.r.modules(b.scope);
                path.push(&self.r.s.crates[krate].unit.name);
                path.reverse();
                Some(path.join("::"))
            }
            "include_str" => String::from_utf8(self.r.s.included(krate, a, x)?.ok()?).ok(),
            "line" => Some(self.r.s.line_column(a, x).0.to_string()),
            "column" => Some(self.r.s.line_column(a, x).1.to_string()),
            "env" | "option_env" => {
                let name = self.r.s.constant(krate, t, &mut (n.b as usize + 1))?;
                self.r.s.env(krate, &name)
            }
            _ => None,
        }
    }
    /// The panic of `panic!` and others with these arguments.
    fn panic_with(&mut self, b: &mut Body, a: u32, x: u32, ids: &[(u32, Id, (u32, u32))], name: &str) -> Id {
        let krate = self.r.defs[b.owner as usize].krate as usize;
        let word = self.r.ast(a).nodes[x as usize].b - 2;
        let mut message = None;
        let before = if name == "unreachable" { "internal error: entered unreachable code: " } else { "" };
        // Before 2021, one argument is a message as it is, or any value.
        if let &[(0, id, (c, y))] = ids
            && self.r.s.edition_at(krate, a, word) < 2021
        {
            let n = self.r.ast(c).nodes[y as usize];
            let is_text = n.kind == K::MacroCall || n.kind == K::Literal && self.text(c, n.tok).ends_with(['"', '#']);
            let text = self.text_value(b, c, y).filter(|_| is_text && before.is_empty()).map(|t| t.replace('{', "{{").replace('}', "}}"));
            if let Some(f) = text.or_else(|| (!before.is_empty()).then(|| format!("{before}{{}}"))).and_then(|t| format::parse(&t, |_| None)) {
                let t = self.t.make(Kind::Adt(self.lang.format_arguments, EMPTY));
                let (args, uses) = if before.is_empty() { (vec![], vec![]) } else { (vec![id], vec![(0, crate::tree::Show::Display)]) };
                let f = crate::tree::Format { template: f.template.into(), args, uses };
                message = Some(self.put_ty(b, E::Format(Box::new(f)), t));
            } else if self.lang.begin_panic != 0 && !self.r.s.has_attribute(krate, "no_std") {
                let t = b.tree.exprs[id as usize].ty;
                let f = self.function(b, self.lang.begin_panic, &[t]);
                return self.put_ty(b, E::Call(f, [id].into()), NEVER);
            }
        }
        if message.is_none() && !ids.is_empty() {
            self.format(b, a, x, ids, before, false);
            message = Some(b.out);
        } else if message.is_none() && !before.is_empty() {
            let str = self.reference(false, STR);
            message = Some(self.put_ty(b, E::Str(before.as_bytes()[..before.len() - 2].into()), str));
        }
        self.put_ty(b, E::Panic(message), NEVER)
    }
    /// What a literal shows as with `{}`, also behind `&`.
    fn literal_text(&mut self, b: &Body, a: u32, x: u32) -> Option<String> {
        let n = self.r.ast(a).nodes[x as usize];
        match n.kind {
            K::Paren | K::Ref => self.literal_text(b, a, n.a),
            K::Literal if self.r.ast(a).tokens.kind[n.tok as usize] == NUMBER => {
                let s = self.text(a, n.tok).replace('_', "");
                let digits = s.trim_end_matches("size").trim_end_matches(|c: char| c.is_ascii_digit());
                let digits = if digits.ends_with(['u', 'i']) { &digits[..digits.len() - 1] } else { &s };
                let v = wide_number(digits)?;
                // No `1.5`, `1e3` or `1f32`.
                let radix = matches!(s.get(..2), Some("0x" | "0o" | "0b"));
                (radix || digits.bytes().all(|c| c.is_ascii_digit())).then(|| v.to_string())
            }
            K::Literal | K::MacroCall => self.text_value(b, a, x),
            _ => None,
        }
    }
    /// `format_args!`, whose first argument is the format string, with a text before it.
    fn format(&mut self, b: &mut Body, a: u32, x: u32, ids: &[(u32, Id, (u32, u32))], before: &str, line: bool) -> Ty {
        let t = self.t.make(Kind::Adt(self.lang.format_arguments, EMPTY));
        let text = ids.first().and_then(|i| self.text_value(b, i.2.0, i.2.1));
        let Some(mut text) = text else {
            if ids.len() == 1 {
                // `panic!(message)` of old editions shows any text.
                if let Some(f) = format::parse(&format!("{before}{{}}"), |_| None) {
                    self.put_ty(
                        b,
                        E::Format(Box::new(crate::tree::Format {
                            template: f.template.into(),
                            args: vec![ids[0].1],
                            uses: vec![(0, crate::tree::Show::Display)],
                        })),
                        t,
                    );
                }
                return t;
            }
            self.put(b, E::Missing("a format string"));
            return t;
        };
        text.insert_str(0, before);
        if line {
            text.push('\n');
        }
        let mut args: Vec<Id> = ids[1..].iter().map(|i| i.1).collect();
        // `{type}` is the variable `r#type`.
        let plain = |s: &str| s.trim_start_matches("r#").to_string();
        let mut names: Vec<(String, usize)> = ids[1..].iter().enumerate().filter(|(_, i)| i.0 != 0).map(|(k, i)| (plain(self.r.s.names.get(i.0)), k)).collect();
        let captured: Vec<(u32, ftl_resolve::Res)> = self.captures.get(&(a, x)).cloned().unwrap_or_default();
        for (n, r) in captured {
            let name = plain(self.r.s.names.get(n));
            if !names.iter().any(|x| x.0 == name) {
                self.named(b, a, x, r);
                names.push((name, args.len()));
                args.push(b.out);
            }
        }
        let literals: Vec<Option<String>> = ids[1..].iter().map(|i| self.literal_text(b, i.2.0, i.2.1)).collect();
        if literals.iter().any(|l| l.is_some()) {
            let at = |arg: Result<usize, &str>| arg.or_else(|n| names.iter().find(|x| x.0 == n).map(|x| x.1).ok_or(())).ok();
            text = format::inline(&text, |arg| literals.get(at(arg)?)?.clone()).unwrap_or(text);
        }
        let f = format::parse(&text, |n| names.iter().find(|x| x.0 == n).map(|x| x.1));
        for &(k, show) in f.iter().flat_map(|f| &f.uses) {
            if show == crate::tree::Show::Usize
                && let Some(&x) = args.get(k)
            {
                let t = b.tree.exprs[x as usize].ty;
                self.commit(|s| s.unify(t, USIZE));
            }
        }
        let e = match f {
            Some(f) if f.plain => E::Format(Box::new(crate::tree::Format { template: f.template.into(), args, uses: vec![] })),
            Some(f) => E::Format(Box::new(crate::tree::Format { template: f.template.into(), args, uses: f.uses.iter().map(|u| (u.0 as u32, u.1)).collect() })),
            None => E::Missing("this format string"),
        };
        self.put_ty(b, e, t);
        t
    }
}

pub fn wide_number(s: &str) -> Option<u128> {
    let (radix, digits) = match s.get(..2) {
        Some("0x") => (16, &s[2..]),
        Some("0o") => (8, &s[2..]),
        Some("0b") => (2, &s[2..]),
        _ => (10, s),
    };
    let end = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    u128::from_str_radix(&digits[..end], radix).ok()
}

/// The length of `b".."`.
fn byte_len(s: &str) -> u64 {
    let raw = s.starts_with("br");
    let s = s[1..].trim_start_matches('r').trim_matches('#');
    let s = s.as_bytes();
    let s = &s[1..s.len() - 1];
    if raw {
        return s.len() as u64;
    }
    let (mut n, mut k) = (0, 0);
    while k < s.len() {
        if s[k] != b'\\' {
            k += 1;
        } else if s[k + 1] == b'\n' {
            // Skips the line break and the spaces after it.
            k += 2;
            while k < s.len() && s[k].is_ascii_whitespace() {
                k += 1;
            }
            continue;
        } else {
            k += if s[k + 1] == b'x' { 4 } else { 2 };
        }
        n += 1;
    }
    n
}
