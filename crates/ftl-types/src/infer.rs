//! Type variables, unification, and finding out which impl a bound is met by.

use std::rc::Rc;

use ftl_syntax::Kind as K;

use crate::items::{Bounds, Cx, key};
use crate::tree::Future;
use crate::ty::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VarKind {
    Any,
    Int,
    Float,
}
/// In the trail: not a value, but that the variable was found to be of some size.
const NOW_SIZED: u32 = 1 << 31;

#[derive(Clone, Copy)]
pub struct Var {
    /// `ERROR` while it is not known.
    value: Ty,
    kind: VarKind,
    /// Stands for the type of something that never has a value.
    pub never: bool,
    /// The type of some value, so no `dyn Trait`, `[T]` or `str`.
    sized: bool,
}

/// Something that has to hold.
#[derive(Clone, Copy, Debug)]
pub enum Need {
    Trait(u32, List),
    /// An associated type with its arguments equals a type.
    Equal(u32, List, Ty),
}

#[derive(Default)]
pub struct Infer {
    pub(crate) vars: Vec<Var>,
    /// Variables that got a value, to undo it.
    trail: Vec<u32>,
    /// How many `probe`s are running.
    trying: u32,
    /// Only hints are looked for, in which a `T` may be a `dyn Trait` that has to have a size.
    pub any_size: bool,
    /// How many trials are going on that may be taken back.
    open: u32,
    /// What was remembered about closures during these trials, which goes with them: it may follow
    /// from what one found out about the closures' variables.
    recent: Vec<Recent>,
    /// Bounds that cannot be decided before more is known about their types.
    undecided: std::collections::HashSet<(bool, u32, List), std::hash::BuildHasherDefault<ftl_resolve::Fx>>,
    pub pending: Vec<Need>,
    /// What the bounds around the body say, with everything that follows.
    pub env: Rc<Bounds>,
    /// What associated types with parameters are under `env`; `None` if nothing is known of them.
    pub local: crate::ty::Map<(u32, List), Option<Ty>>,
    /// What holds under `env`.
    pub held: std::collections::HashSet<(u32, List), std::hash::BuildHasherDefault<ftl_resolve::Fx>>,
    pub depth: u32,
    /// The crate of the body.
    pub krate: u32,
    /// The scope of the block that is being checked.
    pub scope: u32,
    /// What is being looked for, to notice cycles.
    stack: Vec<(u32, List)>,
    /// Bounds that nothing meets.
    pub failed: Vec<Need>,
    /// How the last coercion changes a value.
    pub steps: Vec<(crate::check::Step, Ty)>,
    /// Aliases for `impl Trait` that the body defines, with a variable for what they are.
    pub defines: Vec<(u32, Ty)>,
}

#[derive(Clone, Copy)]
enum Recent {
    Settled(Ty),
    Held(u32, List),
    Projected(u32, List),
}

/// Why a bound holds.
#[derive(Clone, Copy, Debug)]
pub enum Because {
    Impl(u32, List),
    /// A bound of the item, or one on an associated type.
    Bound,
    Object(List),
    Builtin,
    /// A call: the type of the result.
    Call(Ty),
}
#[derive(Clone, Copy, Debug)]
pub enum Answer {
    Yes(Because),
    No,
    Maybe,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tri {
    Yes,
    No,
    Maybe,
}
pub enum Projected {
    Ty(Ty),
    /// It stays `<T as Trait>::Name`.
    Rigid,
    Maybe,
}

impl Cx<'_> {
    // Variables.

    pub fn var(&mut self) -> Ty {
        self.var_of(VarKind::Any)
    }
    pub fn var_of(&mut self, kind: VarKind) -> Ty {
        let k = self.i.vars.len() as u32;
        self.i.vars.push(Var { value: ERROR, kind, never: false, sized: false });
        self.t.make(Kind::Var(k))
    }
    pub fn var_kind(&self, v: u32) -> VarKind {
        self.i.vars[v as usize].kind
    }
    pub fn var_info(&mut self, v: u32) -> &mut Var {
        &mut self.i.vars[v as usize]
    }
    /// Follows a variable to its value.
    pub fn shallow(&self, mut t: Ty) -> Ty {
        while let Kind::Var(v) = self.t.kind(t) {
            // Outside of a body there are none.
            match self.i.vars.get(v as usize) {
                Some(x) if x.value != ERROR => t = x.value,
                _ => break,
            }
        }
        t
    }
    pub fn kind(&self, t: Ty) -> Kind {
        self.t.kind(self.shallow(t))
    }
    /// Replaces all known variables.
    pub fn resolve(&mut self, t: Ty) -> Ty {
        fn go(t: &mut Types, vars: &[Var], x: Ty) -> Ty {
            if !t.has(x, INFER) {
                return x;
            }
            if let Kind::Var(v) = t.kind(x) {
                return match vars.get(v as usize) {
                    Some(y) if y.value != ERROR => go(t, vars, y.value),
                    _ => x,
                };
            }
            t.map_parts(x, &mut |t, y| go(t, vars, y))
        }
        go(&mut self.t, &self.i.vars, t)
    }
    pub fn resolve_list(&mut self, l: List) -> List {
        if !self.t.any(l, INFER) {
            return l;
        }
        let xs: Vec<Ty> = self.t.get(l).to_vec();
        let xs: Vec<Ty> = xs.into_iter().map(|t| self.resolve(t)).collect();
        self.t.list(&xs)
    }
    fn mark(&self) -> usize {
        self.i.trail.len()
    }
    fn undo(&mut self, mark: usize) {
        for v in self.i.trail.drain(mark..) {
            let x = &mut self.i.vars[(v & !NOW_SIZED) as usize];
            if v & NOW_SIZED != 0 { x.sized = false } else { x.value = ERROR }
        }
    }
    fn forget(&mut self, from: usize) {
        for x in self.i.recent.drain(from..) {
            match x {
                Recent::Settled(t) => _ = self.settled.remove(&t),
                Recent::Held(d, l) => _ = (self.held.remove(&(d, l)), self.i.held.remove(&(d, l))),
                Recent::Projected(d, l) => _ = (self.projected.remove(&(d, l)), self.i.local.remove(&(d, l))),
            }
        }
    }
    /// Notes what is remembered about closures. `sure` tells whether all was known about them, as
    /// far as nothing recent says so.
    fn note(&mut self, x: Recent, sure: bool) {
        if self.i.open > 0 && (!sure || !self.i.recent.is_empty()) {
            self.i.recent.push(x);
        }
    }
    /// Runs something and takes back what it found out about variables.
    pub fn probe<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let (mark, pending, vars) = (self.mark(), self.i.pending.len(), self.i.vars.len());
        let recent = self.i.recent.len();
        self.i.trying += 1;
        self.i.open += 1;
        let x = f(self);
        self.i.trying -= 1;
        self.i.open -= 1;
        self.undo(mark);
        self.forget(recent);
        // The same numbers again make the same types again.
        self.i.vars.truncate(vars);
        self.i.pending.truncate(pending);
        x
    }
    /// Keeps what it found out only if it succeeds.
    pub fn commit(&mut self, f: impl FnOnce(&mut Self) -> bool) -> bool {
        let (mark, pending) = (self.mark(), self.i.pending.len());
        let (steps, recent) = (self.i.steps.len(), self.i.recent.len());
        self.i.open += 1;
        let y = f(self);
        self.i.open -= 1;
        if y && self.i.open == 0 {
            self.i.recent.clear();
        }
        if !y {
            self.i.steps.truncate(steps);
            self.undo(mark);
            self.forget(recent);
            self.i.pending.truncate(pending);
        }
        y
    }
    pub fn clear(&mut self) {
        self.i.vars.clear();
        self.i.trail.clear();
        self.i.undecided.clear();
        self.i.pending.clear();
        self.i.failed.clear();
        self.i.defines.clear();
    }

    fn contains(&self, t: Ty, v: u32) -> bool {
        self.any_var(t, &|w| v == w)
    }
    /// Whether a type has a variable for which `f` is true.
    pub fn any_var(&self, t: Ty, f: &dyn Fn(u32) -> bool) -> bool {
        if !self.t.has(t, INFER) {
            return false;
        }
        let all = |l: List| (0..l.1 as usize).any(|k| self.any_var(self.t.at(l, k), f));
        match self.kind(t) {
            Kind::Var(w) => f(w),
            Kind::Ref(_, x) | Kind::Ptr(_, x) | Kind::Slice(x) | Kind::Pat(x, _) => self.any_var(x, f),
            Kind::Array(x, n) => self.any_var(x, f) || self.any_var(n, f),
            Kind::Adt(_, l) | Kind::Tuple(l) | Kind::FnDef(_, l) | Kind::Closure(_, l) | Kind::FnPtr(l, ..) | Kind::Opaque(_, l) | Kind::Assoc(_, l) => all(l),
            Kind::Dyn(_, l, m, _) => all(l) || all(m),
            _ => false,
        }
    }
    /// Notes that a variable is the type of some value.
    pub fn make_sized(&mut self, v: u32) {
        if !std::mem::replace(&mut self.i.vars[v as usize].sized, true) {
            self.i.trail.push(v | NOW_SIZED);
        }
    }
    pub fn is_sized_var(&self, v: u32) -> bool {
        self.i.vars[v as usize].sized
    }
    fn set(&mut self, v: u32, t: Ty) -> bool {
        let kind = self.i.vars[v as usize].kind;
        match (kind, self.t.kind(t)) {
            (VarKind::Any, Kind::Var(w)) => {
                // The other one keeps what is known about it.
                if self.i.vars[v as usize].never && self.i.vars[w as usize].kind == VarKind::Any {
                    self.i.vars[w as usize].never = true;
                }
                if self.i.vars[v as usize].sized {
                    self.make_sized(w);
                }
            }
            (VarKind::Any, k) if self.i.vars[v as usize].sized && !self.i.any_size && (t == STR || matches!(k, Kind::Dyn(..) | Kind::Slice(_))) => {
                return false;
            }
            (VarKind::Any, _) => {
                if self.contains(t, v) {
                    return false;
                }
            }
            (_, Kind::Var(w)) if self.i.vars[w as usize].kind == VarKind::Any => {
                let x = self.t.make(Kind::Var(v));
                return self.set(w, x);
            }
            (VarKind::Int, Kind::Var(w)) if self.i.vars[w as usize].kind == VarKind::Int => {}
            (VarKind::Float, Kind::Var(w)) if self.i.vars[w as usize].kind == VarKind::Float => {}
            (VarKind::Int, Kind::Prim(p)) if is_int(p) => {}
            (VarKind::Float, Kind::Prim(p)) if is_float(p) => {}
            _ => return false,
        }
        self.i.vars[v as usize].value = t;
        self.i.trail.push(v);
        true
    }
    /// Makes two types equal, or says that they cannot be. A failure leaves variables changed.
    pub fn unify(&mut self, a: Ty, b: Ty) -> bool {
        let (a, b) = (self.shallow(a), self.shallow(b));
        if a == b {
            return true;
        }
        let lists = |s: &mut Self, l: List, m: List| l == m || (l.1 == m.1 && (0..l.1 as usize).all(|k| s.unify(s.t.at(l, k), s.t.at(m, k))));
        match (self.t.kind(a), self.t.kind(b)) {
            (Kind::Error, _) | (_, Kind::Error) => true,
            (Kind::Var(v), _) => self.set(v, b),
            (_, Kind::Var(v)) => self.set(v, a),
            (Kind::Opaque(n, _), _) if let Some(&(_, v)) = self.i.defines.iter().find(|d| d.0 == n) => self.unify(v, b),
            (_, Kind::Opaque(n, _)) if let Some(&(_, v)) = self.i.defines.iter().find(|d| d.0 == n) => self.unify(a, v),
            (Kind::Unknown | Kind::Anon(..), _) | (_, Kind::Unknown | Kind::Anon(..)) => true,
            (Kind::Adt(d, l), Kind::Adt(e, m)) => d == e && lists(self, l, m),
            (Kind::Ref(m, x), Kind::Ref(n, y)) | (Kind::Ptr(m, x), Kind::Ptr(n, y)) => m == n && self.unify(x, y),
            (Kind::Slice(x), Kind::Slice(y)) => self.unify(x, y),
            (Kind::Pat(x, p), Kind::Pat(y, q)) => p == q && self.unify(x, y),
            (Kind::Array(x, m), Kind::Array(y, n)) => self.unify(x, y) && self.unify(m, n),
            (Kind::Tuple(l), Kind::Tuple(m)) => lists(self, l, m),
            // Lifetimes are not compared.
            (Kind::FnPtr(l, c, _), Kind::FnPtr(m, d, _)) => c == d && lists(self, l, m),
            (Kind::FnDef(d, l), Kind::FnDef(e, m)) | (Kind::Closure(d, l), Kind::Closure(e, m)) | (Kind::Opaque(d, l), Kind::Opaque(e, m)) => {
                d == e && lists(self, l, m)
            }
            (Kind::Assoc(d, l), Kind::Assoc(e, m)) => d == e && lists(self, l, m),
            (Kind::Dyn(d, l, x, _), Kind::Dyn(e, m, y, _)) => {
                d == e && lists(self, l, m) && (x == y || self.autos_of(x) == self.autos_of(y) && (x.1 != y.1 || lists(self, x, y)))
            }
            (Kind::Opaque(n, l), _) if self.revealing => self.reveal(n, l).is_some_and(|a| self.unify(a, b)),
            (_, Kind::Opaque(n, l)) if self.revealing => self.reveal(n, l).is_some_and(|b| self.unify(a, b)),
            _ => false,
        }
    }
    /// The type behind an `impl Trait`.
    pub fn reveal(&mut self, n: u32, l: List) -> Option<Ty> {
        if self.revealing
            && let Some(t) = self.of_trait(n, l)
        {
            return Some(self.normalize(t));
        }
        if !self.revealed.contains_key(&n) {
            let mut f = self.opaque[n as usize].2;
            if self.r.defs[f as usize].kind == K::TypeAlias {
                f = self.definer(f)?;
            }
            self.tree(f);
        }
        let &t = self.revealed.get(&n)?;
        let t = self.t.subst(t, l);
        // `Map<<T as IntoIterator>::IntoIter, F>` is to be compared with `Map<IntoIter<u32>, F>`.
        Some(if self.revealing { self.normalize(t) } else { t })
    }
    /// What an `impl Trait` that a trait's method returns is for the implementation that is used.
    fn of_trait(&mut self, n: u32, l: List) -> Option<Ty> {
        let f = self.opaque[n as usize].2;
        let tr = self.around(f);
        if tr == 0 || self.r.defs[f as usize].kind != K::Fn || self.r.defs[tr as usize].kind != K::Trait {
            return None;
        }
        let xs = self.t.get(l).to_vec();
        let k = self.generics(tr).identity.len();
        let first = self.t.list(&xs[..k]);
        let mut more = vec![];
        let Answer::Yes(Because::Impl(i, own)) = self.select(tr, first, 0, &mut more) else { return None };
        let m = self.in_impl(i, f)?;
        self.i.pending.extend(more);
        let mut all = self.t.get(own).to_vec();
        all.extend_from_slice(&xs[k..]);
        let all = self.t.list(&all);
        let (says, is) = (self.sig(f).ret, self.sig(m).ret);
        let (says, is) = (self.t.subst(says, l), self.t.subst(is, all));
        self.same_part(says, is, n, 0)
    }
    /// The part of `is` that stands where `says` has `impl Trait` number `n`.
    pub fn same_part(&mut self, says: Ty, is: Ty, n: u32, depth: u32) -> Option<Ty> {
        if !self.t.has(says, HIDDEN) || depth > 8 {
            return None;
        }
        let k = self.t.kind(says);
        if let Kind::Opaque(m, l) = k {
            if m == n {
                return Some(is);
            }
            // `impl Iterator<Item = impl Trait>`
            let bounds = self.alias_bounds(k);
            for &(d, args, to) in &bounds.equal {
                let to = self.t.subst(to, l);
                let args = self.t.subst_list(args, l);
                let mut xs = self.t.get(args).to_vec();
                if xs[0] == says && self.t.has(to, HIDDEN) {
                    xs[0] = is;
                    let args = self.t.list(&xs);
                    let part = self.t.make(Kind::Assoc(d, args));
                    // `impl Future<Output = Result<impl Trait, E>>`
                    let part = self.normalize(part);
                    let part = self.resolve(part);
                    if let Kind::Assoc(..) | Kind::Var(_) = self.t.kind(part) {
                        continue;
                    }
                    if let Some(t) = self.same_part(to, part, n, depth + 1) {
                        return Some(t);
                    }
                }
            }
            return None;
        }
        let mut parts = |t: Ty| {
            let mut all = vec![];
            self.t.map_parts(t, &mut |_, x| {
                all.push(x);
                x
            });
            all
        };
        let (a, b) = (parts(says), parts(is));
        a.into_iter().zip(b).find_map(|(a, b)| self.same_part(a, b, n, depth + 1))
    }
    /// The traits such as `Send` of a trait object.
    pub fn autos_of(&self, l: List) -> Vec<Ty> {
        let is_trait = |t: Ty| matches!(self.t.kind(t), Kind::Name(n) if self.r.defs[n as usize].kind == K::Trait);
        self.t.get(l).iter().step_by(2).copied().take_while(|&t| is_trait(t)).collect()
    }
    pub fn unify_lists(&mut self, l: List, m: List) -> bool {
        l == m || (l.1 == m.1 && (0..l.1 as usize).all(|k| self.unify(self.t.at(l, k), self.t.at(m, k))))
    }
    pub fn could_unify(&mut self, a: Ty, b: Ty) -> bool {
        self.probe(|s| s.unify(a, b))
    }

    // Associated types.

    /// Replaces associated types by what they are. One that depends on a variable becomes a new
    /// variable, with a note to find it later.
    pub fn normalize(&mut self, t: Ty) -> Ty {
        if !self.t.has(t, ALIAS) {
            return t;
        }
        if let Kind::Assoc(d, l) = self.t.kind(t) {
            let args = self.normalize_list(l);
            return match self.project(d, args, 0) {
                Projected::Ty(t) => t,
                Projected::Rigid => self.t.make(Kind::Assoc(d, args)),
                Projected::Maybe => {
                    let v = self.var();
                    self.i.pending.push(Need::Equal(d, args, v));
                    v
                }
            };
        }
        if let Kind::Anon(n, l) = self.t.kind(t) {
            let l = self.normalize_list(l);
            let l = self.resolve_list(l);
            return self.anon_value(n, l).unwrap_or_else(|| self.t.make(Kind::Anon(n, l)));
        }
        // `map_parts` needs a function of `Types` alone, so the parts are done first.
        let parts = self.parts(t);
        let new: Vec<Ty> = parts.iter().map(|&x| self.normalize(x)).collect();
        if parts == new {
            return t;
        }
        let mut k = 0;
        self.t.map_parts(t, &mut |_, _| {
            k += 1;
            new[k - 1]
        })
    }
    pub fn normalize_list(&mut self, l: List) -> List {
        if !self.t.any(l, ALIAS) {
            return l;
        }
        let xs = self.t.get(l).to_vec();
        let xs: Vec<Ty> = xs.into_iter().map(|t| self.normalize(t)).collect();
        self.t.list(&xs)
    }
    fn parts(&mut self, t: Ty) -> Vec<Ty> {
        let mut out = vec![];
        self.t.map_parts(t, &mut |_, x| {
            out.push(x);
            x
        });
        out
    }
    /// Puts in arguments and replaces associated types.
    pub fn instantiate(&mut self, t: Ty, args: List) -> Ty {
        let t = self.t.subst(t, args);
        self.normalize(t)
    }

    pub fn project(&mut self, d: u32, args: List, depth: u32) -> Projected {
        self.i.depth += 1;
        if self.i.depth > if self.revealing { 300 } else { 60 } {
            self.deep("project", d, args);
        }
        let args = self.resolve_list(args);
        let closed = !self.t.any(args, INFER | PARAM | ALIAS | HIDDEN);
        if closed && let Some(&t) = self.projected.get(&(d, args)) {
            self.i.depth -= 1;
            return Projected::Ty(t);
        }
        let fixed = !closed && !self.t.any(args, INFER) && self.settled(args);
        if fixed && let Some(&t) = self.i.local.get(&(d, args)) {
            self.i.depth -= 1;
            return t.map_or(Projected::Rigid, Projected::Ty);
        }
        let sure = !self.t.any(args, CLOSURE) || self.i.open == 0 || self.settled(args);
        let before = self.i.pending.len();
        let r = self.project_inner(d, args, depth);
        self.i.depth -= 1;
        let r = match r {
            Projected::Ty(t) => {
                // What the impl asks for is about known types, too: once it is seen to hold nobody
                // has to ask again, and the answer can be kept. It also says what is still open, as
                // in `impl<U, I: Iterator<Item: IntoIterator<IntoIter = U>>>`.
                if closed || fixed {
                    self.solve(before);
                }
                Projected::Ty(self.resolve(t))
            }
            r => r,
        };
        if fixed && self.i.pending.len() == before {
            if self.t.any(args, CLOSURE) {
                self.note(Recent::Projected(d, args), sure);
            }
            match r {
                Projected::Ty(t) if !self.t.has(t, INFER) && t != ERROR => _ = self.i.local.insert((d, args), Some(t)),
                // Inside of a question it may be only the answer to that one.
                Projected::Rigid if self.i.stack.is_empty() => _ = self.i.local.insert((d, args), None),
                _ => {}
            }
        }
        if closed
            && let Projected::Ty(t) = r
            && self.i.pending.len() == before
        {
            let t = self.resolve(t);
            if !self.t.has(t, INFER | PARAM | ALIAS | HIDDEN) && t != ERROR {
                self.projected.insert((d, args), t);
                if self.t.any(args, CLOSURE) {
                    self.note(Recent::Projected(d, args), sure);
                }
            }
            return Projected::Ty(t);
        }
        r
    }
    fn deep(&mut self, what: &str, d: u32, args: List) {
        let t: Vec<String> = self.t.get(args).to_vec().iter().map(|&t| self.show(t)).collect();
        eprintln!("{what} {} {t:?}", self.r.s.names.get(self.r.defs[d as usize].name));
        if self.i.depth > if self.revealing { 400 } else { 90 } {
            panic!();
        }
    }
    fn project_inner(&mut self, d: u32, args: List, depth: u32) -> Projected {
        let args = self.resolve_list(args);
        let of = self.around(d);
        if of == 0 || self.r.defs[of as usize].kind != K::Trait {
            return Projected::Rigid;
        }
        // `impl Iterator<Item: Copy>` does not say what its items are, but the type behind it does.
        if self.revealing
            && let Kind::Opaque(n, l) = self.kind(self.t.at(args, 0))
            && let Some(t) = self.reveal(n, l)
        {
            let mut xs = self.t.get(args).to_vec();
            xs[0] = t;
            let args = self.t.list(&xs);
            return self.project(d, args, depth);
        }
        let n = self.generics(of).identity.len();
        let mut trait_args = args;
        if n < args.1 as usize {
            let xs = self.t.get(args)[..n].to_vec();
            trait_args = self.t.list(&xs);
        }
        if let Kind::Var(v) = self.kind(self.t.at(args, 0))
            // One that is in no body is left over from a mistake that is told elsewhere.
            && self.i.vars.get(v as usize).is_none_or(|v| v.kind == VarKind::Any)
        {
            return Projected::Maybe;
        }
        // What bounds say about it.
        let env = self.i.env.clone();
        let mut fits = env.equal.iter().filter(|x| x.0 == d);
        if self.t.any(args, INFER) {
            // `&?a: IntoIterator` may be any of `&'a A: ..` and `&'b B: ..`.
            let mut all: Vec<(List, Ty)> = vec![];
            for &(_, l, t) in fits {
                if !all.contains(&(l, t)) && self.probe(|s| s.unify_prefix(l, args)) {
                    all.push((l, t));
                }
            }
            match all[..] {
                [] => {}
                [(l, t)] => {
                    // `Allocator<A, Buffer<T> = X> + Allocator<B>`: only what is known tells which it is.
                    if self.t.any(trait_args, INFER) || self.t.get(args)[n..].iter().any(|&t| self.t.has(t, INFER)) {
                        let own = self.t.get(args)[n..].iter().any(|&t| self.t.has(t, INFER));
                        let first = self.t.get(l)[..n].to_vec();
                        let first = self.t.list(&first);
                        let others = env.traits.iter().any(|o| o.0 == of && o.1 != first && self.probe(|s| s.unify_lists(o.1, trait_args)));
                        if own || others {
                            return Projected::Maybe;
                        }
                    }
                    self.unify_prefix(l, args);
                    return Projected::Ty(t);
                }
                _ => return Projected::Maybe,
            }
        } else if let Some(&(_, _, t)) = fits.find(|x| self.commit(|s| s.unify_prefix(x.1, args))) {
            return Projected::Ty(t);
        }
        let this = self.kind(self.t.at(args, 0));
        let mut from = Some(this);
        while let Some(k @ (Kind::Assoc(_, l) | Kind::Opaque(_, l))) = from {
            let b = self.alias_bounds(k);
            // Bounds of the item come before those of the associated type.
            if b.equal.iter().any(|e| e.0 == d)
                && self.t.any(trait_args, INFER)
                && env.traits.iter().any(|o| o.0 == of && self.probe(|s| s.unify_lists(o.1, trait_args)))
            {
                return Projected::Maybe;
            }
            for &(e, m, t) in &b.equal {
                if e != d {
                    continue;
                }
                let m = self.t.subst_list(m, l);
                let m = self.normalize_list(m);
                if self.commit(|s| s.unify_prefix(m, args)) {
                    let t = self.t.subst(t, l);
                    return Projected::Ty(self.normalize(t));
                }
            }
            from = self.taken_from(k);
        }
        if d == self.lang.discriminant_type {
            return match this {
                Kind::Param(..) | Kind::Assoc(..) | Kind::Opaque(..) => Projected::Rigid,
                Kind::Adt(d, _) => Projected::Ty(self.discriminant(d)),
                _ => Projected::Ty(U8),
            };
        }
        if d == self.lang.metadata_type {
            return match this {
                Kind::Var(_) => Projected::Maybe,
                Kind::Slice(_) | Kind::Prim(2) => Projected::Ty(USIZE),
                Kind::Dyn(..) if self.lang.dyn_metadata != 0 => {
                    let l = self.t.list(&[self.t.at(args, 0)]);
                    Projected::Ty(self.t.make(Kind::Adt(self.lang.dyn_metadata, l)))
                }
                Kind::Dyn(..) => Projected::Rigid,
                // That of the last field.
                Kind::Adt(e, l) => match self.open_end(e, l) {
                    Some(t) => {
                        let args = self.t.list(&[t]);
                        let p = self.t.make(Kind::Assoc(d, args));
                        Projected::Ty(self.normalize(p))
                    }
                    None => Projected::Ty(UNIT),
                },
                Kind::Param(..) | Kind::Assoc(..) if !self.has_size(self.t.at(args, 0)) => Projected::Rigid,
                _ => Projected::Ty(UNIT),
            };
        }
        let mut more = vec![];
        let r = match self.select(of, trait_args, depth, &mut more) {
            Answer::Maybe => Projected::Maybe,
            Answer::No | Answer::Yes(Because::Bound | Because::Builtin) => Projected::Rigid,
            Answer::Yes(Because::Call(t)) if d == self.lang.async_fn_once_output => {
                self.i.pending.append(&mut more);
                let l = self.t.list(&[t]);
                let p = self.t.make(Kind::Assoc(self.lang.future_output, l));
                Projected::Ty(self.normalize(p))
            }
            Answer::Yes(Because::Call(t)) => Projected::Ty(t),
            Answer::Yes(Because::Object(equal)) => {
                let name = self.t.make(Kind::Name(d));
                let pairs = self.t.get(equal).to_vec();
                match pairs.chunks(2).find(|p| p[0] == name) {
                    Some(p) => Projected::Ty(p[1]),
                    None => {
                        // What the trait says about those that it needs.
                        let Kind::Dyn(t, own, ..) = this else { return Projected::Rigid };
                        let mut first = vec![self.t.at(args, 0)];
                        first.extend_from_slice(self.t.get(own));
                        let first = self.t.list(&first);
                        let b = self.elaborate(&Bounds { traits: vec![(t, first)], equal: vec![] });
                        for (e, l, t) in b.equal {
                            if e == d && self.commit(|s| s.unify_prefix(l, args)) {
                                return Projected::Ty(self.normalize(t));
                            }
                        }
                        Projected::Rigid
                    }
                }
            }
            Answer::Yes(Because::Impl(i, impl_args)) => {
                let (item, first) = match self.in_impl(i, d) {
                    Some(item) => (item, impl_args),
                    None => (d, trait_args),
                };
                // Its own arguments follow those of the impl.
                let mut all = self.t.get(first).to_vec();
                all.extend_from_slice(&self.t.get(args).to_vec()[n..]);
                let all = self.t.list(&all);
                let t = self.alias_or_none(item);
                match t {
                    Some(t) => {
                        self.i.pending.extend(more.iter().copied());
                        more.clear();
                        Projected::Ty(self.instantiate(t, all))
                    }
                    None => Projected::Rigid,
                }
            }
        };
        self.i.pending.extend(more);
        r
    }
    fn has_size(&mut self, t: Ty) -> bool {
        let env = self.i.env.clone();
        self.is_sized(t) || env.traits.iter().any(|b| b.0 == self.lang.sized && self.t.at(b.1, 0) == t)
    }
    /// The type that an associated type is given; none for one that a trait only declares.
    fn alias_or_none(&mut self, d: u32) -> Option<Ty> {
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        (ast.list(ast.nodes[def.node as usize].a)[3] != 0).then(|| self.alias(d))
    }
    /// Unifies as many as the first list has.
    fn unify_prefix(&mut self, l: List, m: List) -> bool {
        l.1 <= m.1 && (0..l.1 as usize).all(|k| self.unify(self.t.at(l, k), self.t.at(m, k)))
    }

    // Bounds.

    /// Traits that every type has as far as inference is concerned.
    fn always(&self, d: u32) -> bool {
        let l = &self.lang;
        self.autos[d as usize] || [l.meta_sized, l.pointee_sized, l.destruct, l.freeze, l.pointee_trait, l.discriminant_kind].contains(&d)
    }
    pub fn need(&mut self, d: u32, args: List) {
        if d != self.lang.sized && !self.always(d) {
            self.i.pending.push(Need::Trait(d, args));
        }
    }
    /// Takes on the bounds of an item for these arguments.
    pub fn need_bounds(&mut self, d: u32, args: List) {
        let b = self.bounds(d);
        let g = self.generics(d);
        for (k, &own) in g.identity.iter().enumerate().take(args.1 as usize).skip(g.parent) {
            // In `|x: &_| x as &dyn Any` for a `Fn(&T)`, `_` is not `dyn Any`, as `T` has a size.
            if let Kind::Var(v) = self.kind(self.t.at(args, k))
                && self.is_sized(own)
            {
                self.make_sized(v);
            }
        }
        self.need_all(&b, args);
    }
    pub fn need_all(&mut self, b: &Bounds, args: List) {
        for &(t, l) in &b.traits {
            if t == self.lang.sized || self.always(t) {
                continue;
            }
            let l = self.t.subst_list(l, args);
            let l = self.normalize_list(l);
            self.need(t, l);
        }
        for &(t, l, to) in &b.equal {
            let l = self.t.subst_list(l, args);
            let l = self.normalize_list(l);
            let to = self.instantiate(to, args);
            self.i.pending.push(Need::Equal(t, l, to));
        }
    }
    /// Works on what is pending until nothing changes.
    pub fn progress(&mut self) {
        loop {
            let work = std::mem::take(&mut self.i.pending);
            if work.is_empty() {
                return;
            }
            let before = self.i.trail.len();
            let mut left = vec![];
            let mut done = false;
            for w in work {
                let mut key = match w {
                    Need::Trait(d, l) => (true, d, l),
                    Need::Equal(d, l, _) => (false, d, l),
                };
                key.2 = self.resolve_list(key.2);
                if self.i.undecided.contains(&key) {
                    left.push(w);
                    continue;
                }
                match self.meet(w) {
                    Tri::Yes => done = true,
                    Tri::No => self.i.failed.push(w),
                    Tri::Maybe => {
                        // What a closure is, or an `impl Trait`, becomes known without a variable.
                        if self.i.trying == 0 && !self.t.any(key.2, CLOSURE | HIDDEN) {
                            // It may have found out something about them.
                            let l = self.resolve_list(key.2);
                            if l == key.2 {
                                self.i.undecided.insert(key);
                            }
                        }
                        left.push(w)
                    }
                }
            }
            left.append(&mut self.i.pending);
            self.i.pending = left;
            if !done && self.i.trail.len() == before {
                return;
            }
        }
    }
    /// Finds what the pending `<T as Trait>::Name` are whose `T` is known by now.
    pub fn names_of_the_known(&mut self) {
        for w in self.i.pending.clone() {
            if let Need::Equal(_, l, t) = w
                && self.is_var(t)
                && let first = self.t.at(l, 0)
                && !self.is_var(first)
            {
                self.meet(w);
            }
        }
    }
    /// Works on what is pending from `from` on by itself, and tells whether all of it holds.
    fn solve(&mut self, from: usize) -> bool {
        if self.i.pending.len() == from {
            return true;
        }
        if self.i.depth > if self.revealing { 200 } else { 40 } {
            return false;
        }
        let mine = self.i.pending.drain(from..).collect();
        let outer = std::mem::replace(&mut self.i.pending, mine);
        let failed = self.i.failed.len();
        self.progress();
        let left = std::mem::replace(&mut self.i.pending, outer);
        self.i.pending.extend(left);
        // Whoever asked finds out that these fail: this may be only a trial.
        self.i.pending.extend(self.i.failed.drain(failed..));
        self.i.pending.len() == from
    }
    fn meet(&mut self, w: Need) -> Tri {
        match w {
            Need::Trait(d, args) => {
                let args = self.resolve_list(args);
                let lasting = self.lasting(d, args);
                if lasting && self.is_held(d, args) {
                    return Tri::Yes;
                }
                let mut more = vec![];
                match self.select(d, args, 0, &mut more) {
                    Answer::Yes(_) => {
                        let from = self.i.pending.len();
                        self.i.pending.extend(more);
                        if lasting && self.solve(from) {
                            self.hold(d, args);
                        }
                        Tri::Yes
                    }
                    Answer::No => Tri::No,
                    Answer::Maybe => Tri::Maybe,
                }
            }
            Need::Equal(d, args, t) => match self.project(d, args, 0) {
                Projected::Ty(u) => {
                    if self.unify(t, u) {
                        Tri::Yes
                    } else {
                        Tri::No
                    }
                }
                Projected::Rigid => {
                    let args = self.resolve_list(args);
                    let u = self.t.make(Kind::Assoc(d, args));
                    if self.unify(t, u) { Tri::Yes } else { Tri::No }
                }
                Projected::Maybe => Tri::Maybe,
            },
        }
    }
    /// Whether an answer about these types stays the same.
    fn lasting(&mut self, d: u32, l: List) -> bool {
        // What a closure captures is known only after its body.
        !self.t.any(l, INFER) && (!self.t.any(l, CLOSURE) || d != self.lang.copy && d != self.lang.clone) && self.settled(l)
    }
    /// Whether all is known about how the closures in some types are called, and no `impl Trait` in
    /// them is one that this body defines.
    fn settled(&mut self, l: List) -> bool {
        (0..l.1 as usize).all(|k| {
            let t = self.t.at(l, k);
            !self.t.has(t, CLOSURE | HIDDEN) || self.settled_type(t)
        })
    }
    fn settled_type(&mut self, t: Ty) -> bool {
        if self.settled.contains(&t) {
            return true;
        }
        let mut sure = true;
        let own = match self.t.kind(t) {
            Kind::Closure(n, _) => {
                let c = &self.closures[n as usize];
                let (params, ret) = (c.params, c.ret);
                sure = !self.t.any(params, INFER) && !self.t.has(ret, INFER);
                let (params, ret) = (self.resolve_list(params), self.resolve(ret));
                // They may name other closures, or this one's owner, but that is no question here.
                !self.t.any(params, INFER | HIDDEN) && !self.t.has(ret, INFER | HIDDEN)
            }
            Kind::Opaque(n, _) => !self.revealing && self.i.defines.iter().all(|d| d.0 != n),
            _ => true,
        };
        let r = own && self.parts(t).into_iter().all(|x| !self.t.has(x, CLOSURE | HIDDEN) || self.settled_type(x));
        if r && !self.t.has(t, HIDDEN) {
            self.settled.insert(t);
            self.note(Recent::Settled(t), sure);
        }
        r
    }
    /// Whether something can hold, without finding out anything about variables.
    pub fn holds(&mut self, w: Need, depth: u32) -> Tri {
        // Where no variables are involved a yes stays one.
        let w = match w {
            Need::Trait(d, l) => Need::Trait(d, self.resolve_list(l)),
            w => w,
        };
        let kept = match w {
            Need::Trait(d, l) if self.lasting(d, l) => Some((d, l)),
            _ => None,
        };
        if kept.is_some_and(|(d, l)| self.is_held(d, l)) {
            return Tri::Yes;
        }
        // While code is made all types are known, and a doubt would choose the wrong implementation.
        if depth > if self.revealing { 128 } else { 12 } {
            return Tri::Maybe;
        }
        let r = self.holds_inner(w, depth);
        if let Some((d, l)) = kept
            && r == Tri::Yes
        {
            self.hold(d, l);
        }
        r
    }
    fn is_held(&self, d: u32, l: List) -> bool {
        self.held.contains(&(d, l)) || self.i.held.contains(&(d, l))
    }
    /// Remembers that this holds: always, or under the bounds of this body.
    fn hold(&mut self, d: u32, l: List) {
        let new = if self.t.any(l, PARAM | ALIAS | HIDDEN) { self.i.held.insert((d, l)) } else { self.held.insert((d, l)) };
        if new && self.t.any(l, CLOSURE) {
            self.note(Recent::Held(d, l), true);
        }
    }
    fn holds_inner(&mut self, w: Need, depth: u32) -> Tri {
        self.probe(|s| {
            let mut more = vec![];
            let from = s.i.pending.len();
            let mut out = match w {
                Need::Trait(d, args) => match s.select(d, args, depth, &mut more) {
                    Answer::No => return Tri::No,
                    Answer::Maybe => return Tri::Maybe,
                    Answer::Yes(_) => Tri::Yes,
                },
                Need::Equal(d, args, t) => {
                    let u = match s.project(d, args, depth) {
                        Projected::Maybe => return Tri::Maybe,
                        Projected::Ty(u) => u,
                        Projected::Rigid => {
                            let args = s.resolve_list(args);
                            s.t.make(Kind::Assoc(d, args))
                        }
                    };
                    if s.unify(t, u) { Tri::Yes } else { return Tri::No }
                }
            };
            more.extend(s.i.pending.drain(from..));
            match s.all_hold(&more, depth + 1) {
                Tri::Yes => {}
                n => out = n,
            }
            out
        })
    }
    /// Whether all of these hold together. What must be equal gets unified if that decides others:
    /// in `impl<A: Go, P: Deref<Target = A>> Go for P`, only the second bound tells what `A` is.
    pub fn all_hold(&mut self, needs: &[Need], depth: u32) -> Tri {
        let mut open = vec![];
        for &m in needs {
            match self.holds(m, depth) {
                Tri::No => return Tri::No,
                Tri::Maybe => open.push(m),
                Tri::Yes => {}
            }
        }
        if open.iter().any(|m| matches!(m, Need::Trait(..))) && (depth < 6 || self.revealing) {
            let mut told = false;
            for &m in needs {
                if let Need::Equal(d, args, t) = m
                    && matches!(self.kind(t), Kind::Var(_))
                {
                    let from = self.i.pending.len();
                    let u = match self.project(d, args, depth) {
                        Projected::Ty(u) => Some(u),
                        // The `D::Target` of a parameter.
                        Projected::Rigid => {
                            let args = self.resolve_list(args);
                            Some(self.t.make(Kind::Assoc(d, args)))
                        }
                        Projected::Maybe => None,
                    };
                    if let Some(u) = u {
                        if !self.unify(t, u) {
                            return Tri::No;
                        }
                        told = true;
                    }
                    self.i.pending.truncate(from);
                }
            }
            if told {
                let mut still = false;
                for m in open {
                    match self.holds(m, depth) {
                        Tri::No => return Tri::No,
                        Tri::Maybe => still = true,
                        Tri::Yes => {}
                    }
                }
                return if still { Tri::Maybe } else { Tri::Yes };
            }
        }
        if open.is_empty() { Tri::Yes } else { Tri::Maybe }
    }
    pub fn has_trait(&mut self, d: u32, args: &[Ty]) -> Tri {
        let l = self.t.list(args);
        self.holds(Need::Trait(d, l), 0)
    }

    /// Finds what makes `args[0]: d<args[1..]>` true and unifies the arguments with it. What else
    /// has to hold for it goes to `more`.
    pub fn select(&mut self, d: u32, args: List, depth: u32, more: &mut Vec<Need>) -> Answer {
        self.i.depth += 1;
        if self.i.depth > if self.revealing { 300 } else { 60 } {
            self.deep("select", d, args);
        }
        let r = self.select_inner(d, args, depth, more);
        self.i.depth -= 1;
        r
    }
    /// For `<T as Load>::Value`, `T`: a bound `Load<Value: Read>` is with that.
    fn taken_from(&self, k: Kind) -> Option<Kind> {
        let Kind::Assoc(_, l) = k else { return None };
        (l.1 > 0).then(|| self.kind(self.t.at(l, 0)))
    }
    fn select_inner(&mut self, d: u32, args: List, depth: u32, more: &mut Vec<Need>) -> Answer {
        if self.always(d) {
            return Answer::Yes(Because::Builtin);
        }
        let args = self.resolve_list(args);
        let this = self.t.at(args, 0);
        if this == ERROR || this == UNKNOWN {
            return Answer::Yes(Because::Builtin);
        }
        // Bounds of the item come first.
        let env = self.i.env.clone();
        let infer = self.t.any(args, INFER);
        let mut fits = vec![];
        for (k, &(t, l)) in env.traits.iter().enumerate() {
            if t != d {
                continue;
            }
            if l == args {
                return Answer::Yes(Because::Bound);
            }
            if self.probe(|s| s.unify_lists(l, args)) {
                fits.push(k);
            }
        }
        let k = self.t.kind(this);
        if let Kind::Var(v) = k
            && self.i.vars[v as usize].kind == VarKind::Any
        {
            return Answer::Maybe;
        }
        if let Some(&f) = fits.first() {
            if fits.len() > 1 && infer {
                return Answer::Maybe;
            }
            self.unify_lists(env.traits[f].1, args);
            return Answer::Yes(Because::Bound);
        }
        // With types that are known there is one answer, however far it is: numbers as types divide in many steps.
        let most = if self.revealing { 128 } else { 24 };
        if self.i.stack.contains(&(d, args)) || depth > most {
            return if depth > most { Answer::Maybe } else { Answer::No };
        }
        if let Some(a) = self.builtin(d, k, args, more) {
            return a;
        }
        let mut from = Some(k);
        while let Some(k @ (Kind::Assoc(_, l) | Kind::Opaque(_, l))) = from {
            let mut fit = None;
            for &(t, m) in &self.alias_bounds(k).traits {
                if t == d {
                    let m = self.t.subst_list(m, l);
                    let m = self.normalize_list(m);
                    if m == args {
                        return Answer::Yes(Because::Bound);
                    }
                    if fit != Some(m) && self.probe(|s| s.unify_lists(m, args)) {
                        // `Int: Into<u128> + Into<Self::Long>`
                        if fit.is_some() && infer {
                            return Answer::Maybe;
                        }
                        fit = fit.or(Some(m));
                    }
                }
            }
            if let Some(m) = fit {
                self.unify_lists(m, args);
                return Answer::Yes(Because::Bound);
            }
            from = self.taken_from(k);
        }
        if let Kind::Dyn(t, own, equal, _) = k {
            let mut first = vec![this];
            first.extend_from_slice(self.t.get(own));
            let first = self.t.list(&first);
            let b = self.elaborate(&Bounds { traits: vec![(t, first)], equal: vec![] });
            let mut fit = None;
            for (t, m) in b.traits {
                if t == d {
                    let m = self.normalize_list(m);
                    if fit != Some(m) && self.probe(|s| s.unify_lists(m, args)) {
                        // `dyn A` with `trait A: B<u8> + B<u16>`
                        if fit.is_some() && infer {
                            return Answer::Maybe;
                        }
                        fit = fit.or(Some(m));
                    }
                }
            }
            if let Some(m) = fit {
                self.unify_lists(m, args);
                return Answer::Yes(Because::Object(equal));
            }
        }
        self.i.stack.push((d, args));
        let r = self.select_impl(d, k, args, infer, depth, more);
        self.i.stack.pop();
        r
    }
    /// What is open in `args`, when all of these implementations say the same about it. They are
    /// special cases of each other then.
    fn same_args(&mut self, fits: &[(u32, bool)], args: List) -> Option<List> {
        let mut all = None;
        for &(i, _) in fits {
            let old = (std::mem::take(&mut self.i.pending), std::mem::take(&mut self.i.failed));
            let mut out = None;
            self.probe(|s| {
                if let Some(l) = s.match_impl(i, args) {
                    s.need_bounds(i, l);
                    s.progress();
                    if s.i.failed.is_empty() {
                        out = Some(s.resolve_list(args));
                    }
                }
            });
            (self.i.pending, self.i.failed) = old;
            let l = out?;
            if self.t.any(l, INFER) || all.is_some_and(|a| a != l) {
                return None;
            }
            all = Some(l);
        }
        all
    }
    /// Whether the bounds of an impl that is about these types may be met.
    fn may_hold(&mut self, i: u32, args: List, depth: u32) -> bool {
        self.probe(|s| {
            let Some(l) = s.match_impl(i, args) else { return false };
            let from = s.i.pending.len();
            s.need_bounds(i, l);
            let all: Vec<Need> = s.i.pending.drain(from..).collect();
            s.all_hold(&all, depth + 1) != Tri::No
        })
    }
    fn select_impl(&mut self, d: u32, k: Kind, args: List, infer: bool, depth: u32, more: &mut Vec<Need>) -> Answer {
        let closed = !infer && !self.t.any(args, PARAM | ALIAS | HIDDEN);
        if closed
            && let Some(&(i, l)) = self.chosen.get(&(d, args))
            && self.sees(self.i.krate, self.r.defs[i as usize].krate)
        {
            let from = self.i.pending.len();
            self.need_bounds(i, l);
            more.extend(self.i.pending.drain(from..));
            return Answer::Yes(Because::Impl(i, l));
        }
        let mut impls = vec![];
        match key(k) {
            Some(key) => impls.extend(self.by_trait.get(&(d, key)).into_iter().flatten()),
            // `{integer}` can be any of the integers.
            None if matches!(k, Kind::Var(_)) => {
                let Kind::Var(v) = k else { unreachable!() };
                let range = if self.i.vars[v as usize].kind == VarKind::Int { 3..=14 } else { 15..=18u8 };
                for p in range {
                    impls.extend(self.by_trait.get(&(d, key(Kind::Prim(p)).unwrap())).into_iter().flatten());
                }
            }
            None => {}
        }
        impls.extend(self.blanket.get(&d).into_iter().flatten());
        impls.retain(|&i| self.sees(self.i.krate, self.r.defs[i as usize].krate));
        let mut fits: Vec<(u32, bool)> = vec![];
        let mut sure = 0;
        for i in impls {
            let Some((_, l)) = self.implementation(i).of else { continue };
            if (0..l.1 as usize).all(|k| self.could_be(self.t.at(l, k), self.t.at(args, k)))
                && self.probe(|s| s.match_impl(i, args).is_some_and(|l| !s.lacks_auto(i, l)))
            {
                fits.push((i, self.implementation(i).negative));
                // With this many, more is needed about the types first, whatever the rest says.
                while infer && fits.len() > 1 && sure < fits.len() {
                    if self.may_hold(fits[sure].0, args, depth) {
                        sure += 1;
                    } else {
                        fits.remove(sure);
                    }
                }
                if sure > if depth == 0 { 4 } else { 1 } {
                    return Answer::Maybe;
                }
            }
        }
        if fits.len() > 1 && !infer {
            fits.retain(|&(i, _)| self.may_hold(i, args, depth));
        }
        let mut infer = infer;
        if infer
            && depth == 0
            && matches!(fits.len(), 2..=4)
            && let Some(l) = self.same_args(&fits, args)
        {
            self.unify_lists(args, l);
            infer = false;
        }
        match fits[..] {
            [] => Answer::No,
            [_, _, ..] if infer => Answer::Maybe,
            // With several, one is a special case of the others: it is for the fewest types.
            _ => {
                let special = |s: &Self, i: u32| s.blanket.get(&d).is_some_and(|b| b.contains(&i));
                let &(i, negative) = fits.iter().find(|f| !special(self, f.0)).unwrap_or(&fits[fits.len() - 1]);
                if negative {
                    return Answer::No;
                }
                let before = self.i.pending.len();
                let l = self.match_impl(i, args).unwrap();
                if closed && fits.len() == 1 && self.i.pending.len() == before {
                    let l = self.resolve_list(l);
                    if !self.t.any(l, INFER | PARAM | ALIAS | HIDDEN) {
                        self.chosen.insert((d, args), (i, l));
                    }
                }
                let from = self.i.pending.len();
                self.need_bounds(i, l);
                more.extend(self.i.pending.drain(from..));
                Answer::Yes(Because::Impl(i, l))
            }
        }
    }
    /// Whether a type of an impl may stand for `t`. This is cheap and says yes in doubt.
    fn could_be(&self, x: Ty, t: Ty) -> bool {
        if x == t {
            return true;
        }
        let k = self.t.kind(x);
        if matches!(k, Kind::Param(..)) {
            return true;
        }
        let t = self.shallow(t);
        let all = |l: List, m: List| l.1 != m.1 || (0..l.1 as usize).all(|k| self.could_be(self.t.at(l, k), self.t.at(m, k)));
        match (k, self.t.kind(t)) {
            (Kind::Adt(d, l), Kind::Adt(e, m)) => d == e && all(l, m),
            (Kind::Tuple(l), Kind::Tuple(m)) => l.1 == m.1 && all(l, m),
            (Kind::Ref(a, x), Kind::Ref(b, y)) | (Kind::Ptr(a, x), Kind::Ptr(b, y)) => a == b && self.could_be(x, y),
            (Kind::Slice(x), Kind::Slice(y)) => self.could_be(x, y),
            (Kind::Array(x, n), Kind::Array(y, m)) => self.could_be(x, y) && self.could_be(n, m),
            (Kind::Prim(a), Kind::Prim(b)) => a == b,
            (Kind::Const(a), Kind::Const(b)) => a == b,
            (Kind::Wide(..), Kind::Const(_) | Kind::Wide(..)) | (Kind::Const(_), Kind::Wide(..)) => k == self.t.kind(t),
            (Kind::Adt(..) | Kind::Tuple(_) | Kind::Ref(..) | Kind::Ptr(..) | Kind::Slice(_) | Kind::Array(..), Kind::Prim(_))
            | (Kind::Prim(_), Kind::Adt(..) | Kind::Tuple(_) | Kind::Ref(..) | Kind::Ptr(..) | Kind::Slice(_) | Kind::Array(..))
            | (Kind::Adt(..), Kind::Ref(..) | Kind::Ptr(..) | Kind::Tuple(_) | Kind::Slice(_) | Kind::Array(..))
            | (Kind::Ref(..), Kind::Adt(..) | Kind::Ptr(..) | Kind::Tuple(_) | Kind::Slice(_) | Kind::Array(..)) => false,
            _ => true,
        }
    }
    /// The arguments of an impl for which it is about these types.
    pub fn match_impl(&mut self, i: u32, args: List) -> Option<List> {
        let (_, l) = self.implementation(i).of?;
        let own = self.fresh(i);
        let l = self.t.subst_list(l, own);
        // Compare what is cheap before looking at associated types.
        for k in 0..l.1 as usize {
            let (x, y) = (self.t.at(l, k), self.t.at(args, k));
            if !self.t.has(x, ALIAS) && !self.unify(x, y) {
                return None;
            }
        }
        for k in 0..l.1 as usize {
            let (x, y) = (self.t.at(l, k), self.t.at(args, k));
            if self.t.has(x, ALIAS) {
                let x = self.normalize(x);
                if !self.unify(x, y) {
                    return None;
                }
            }
        }
        self.sized_args(i, own).then_some(own)
    }
    /// Whether these arguments have a size, except where the item says `?Sized`.
    pub fn sized_args(&mut self, d: u32, args: List) -> bool {
        self.bounds(d);
        let g = self.generics(d);
        (0..args.1 as usize).all(|k| {
            let t = self.shallow(self.t.at(args, k));
            let open = match self.t.kind(t) {
                Kind::Slice(_) | Kind::Dyn(..) | Kind::Prim(2) => true,
                Kind::Adt(d, l) => self.ends_open(d, l),
                Kind::Param(..) | Kind::Assoc(..) => !self.has_size(t),
                _ => false,
            };
            !open || !self.is_sized(g.identity[k])
        })
    }
    /// Whether the last field of a struct has no size, and so the struct has none.
    fn ends_open(&mut self, d: u32, args: List) -> bool {
        // What its fields need is not to be proven here.
        let from = self.i.pending.len();
        let open = self.open_end(d, args).is_some();
        self.i.pending.truncate(from);
        open
    }
    /// Whether no value can have this type, as it has no size.
    pub fn is_open(&mut self, t: Ty) -> bool {
        match self.kind(t) {
            Kind::Dyn(..) | Kind::Slice(_) | Kind::Prim(2) => true,
            Kind::Adt(d, l) => self.ends_open(d, l),
            _ => false,
        }
    }
    /// The same, but not for what ends in a parameter that may have no size.
    pub fn is_certainly_open(&mut self, t: Ty) -> bool {
        // Looking at fields may leave new bounds to prove, which are nobody's here.
        self.probe(|s| {
            let end = match s.kind(t) {
                Kind::Adt(d, l) => s.open_end(d, l),
                _ => Some(t),
            };
            end.is_some_and(|t| matches!(s.kind(t), Kind::Dyn(..) | Kind::Slice(_) | Kind::Prim(2)))
        })
    }
    /// Whether a struct can end in something without a size, whatever its arguments are here.
    pub fn may_be_open(&mut self, d: u32) -> bool {
        self.bounds(d);
        let l = self.identity(d);
        self.ends_open(d, l)
    }
    /// The type without a size at the end of a struct.
    fn open_end(&mut self, d: u32, args: List) -> Option<Ty> {
        // What the last field is, without the arguments: most have a size whatever these are.
        let last = match self.last_fields.get(&d) {
            Some(&t) => t,
            None => {
                let mut t = None;
                if self.r.defs[d as usize].kind == K::Struct {
                    // Finds `?Sized`.
                    self.bounds(d);
                    t = self.fields(d).last().map(|f| f.ty).filter(|&t| match self.t.kind(t) {
                        Kind::Slice(_) | Kind::Dyn(..) | Kind::Prim(2) | Kind::Assoc(..) => true,
                        Kind::Param(..) => !self.is_sized(t),
                        Kind::Adt(e, _) => e != d,
                        _ => false,
                    });
                    if let Some(u) = t
                        && let Kind::Adt(e, l) = self.t.kind(u)
                        && !self.ends_open(e, l)
                        // That one never does, or it would depend on arguments that are known here.
                        && (self.last_fields.get(&e) == Some(&None) || !self.t.get(l).iter().any(|&x| self.t.has(x, PARAM)))
                    {
                        t = None;
                    }
                }
                self.last_fields.insert(d, t);
                t
            }
        };
        let t = self.instantiate(last?, args);
        let t = self.shallow(t);
        match self.t.kind(t) {
            Kind::Slice(_) | Kind::Dyn(..) | Kind::Prim(2) => Some(t),
            Kind::Adt(e, l) => self.open_end(e, l),
            Kind::Param(..) | Kind::Assoc(..) => (!self.has_size(t)).then_some(t),
            _ => None,
        }
    }
    /// New variables for all parameters of an item.
    pub fn fresh(&mut self, d: u32) -> List {
        let n = self.generics(d).identity.len();
        let xs: Vec<Ty> = (0..n).map(|_| self.var()).collect();
        self.t.list(&xs)
    }

    /// The parameters and result of something that can be called without an impl.
    pub fn callable(&mut self, k: Kind) -> Option<(List, Ty)> {
        match k {
            Kind::FnDef(d, l) => {
                let s = self.sig(d);
                let xs: Vec<Ty> = s.params.iter().map(|&t| self.instantiate(t, l)).collect();
                let ret = self.instantiate(s.ret, l);
                Some((self.t.list(&xs), ret))
            }
            Kind::FnPtr(l, ..) => {
                let xs = self.t.get(l).to_vec();
                let n = xs.len() - 1;
                Some((self.t.list(&xs[..n]), xs[n]))
            }
            Kind::Closure(n, l) if self.closures[n as usize].future == Future::No => {
                let (owner, params, ret) = (self.closures[n as usize].owner, self.closures[n as usize].params, self.closures[n as usize].ret);
                // They may have an item of an `impl Iterator` in them, which is known only later.
                if self.identity(owner) == l && !(self.revealing && (self.t.has(ret, HIDDEN) || self.t.any(params, HIDDEN))) {
                    return Some((params, ret));
                }
                let xs: Vec<Ty> = self.t.get(params).to_vec().into_iter().map(|t| self.instantiate(t, l)).collect();
                let ret = self.instantiate(ret, l);
                Some((self.t.list(&xs), ret))
            }
            _ => None,
        }
    }
    fn builtin(&mut self, d: u32, k: Kind, args: List, more: &mut Vec<Need>) -> Option<Answer> {
        let yes = Some(Answer::Yes(Because::Builtin));
        if d == self.lang.sized
            && let Kind::Adt(d, l) = k
        {
            return if self.ends_open(d, l) { Some(Answer::No) } else { yes };
        }
        if (d == self.lang.copy || d == self.lang.clone) && self.output_of(k).is_some() {
            return Some(Answer::No);
        }
        let l = &self.lang;
        if d == l.sized {
            let sized = match k {
                Kind::Slice(_) | Kind::Dyn(..) | Kind::Prim(2) => false,
                Kind::Param(..) | Kind::Assoc(..) => self.is_sized(self.t.at(args, 0)),
                _ => true,
            };
            return if sized { yes } else { Some(Answer::No) };
        }
        if d == l.call || d == l.call_mut || d == l.fn_once {
            let (params, ret) = self.callable(k)?;
            let tuple = self.t.make(Kind::Tuple(params));
            let given = self.t.at(args, 1);
            return Some(if self.unify(given, tuple) { Answer::Yes(Because::Call(ret)) } else { Answer::No });
        }
        if d == l.copy || d == l.clone {
            let parts = match k {
                Kind::Tuple(p) => self.t.get(p).to_vec(),
                Kind::Array(t, _) if d == l.copy => vec![t],
                // In the body that it is in, nobody knows yet.
                Kind::Closure(n, l) => self.captured_types(n, l).unwrap_or_default(),
                Kind::FnDef(..) | Kind::FnPtr(..) | Kind::Never => vec![],
                Kind::Var(_) => return yes,
                _ => return None,
            };
            for p in parts {
                let l = self.t.list(&[p]);
                more.push(Need::Trait(d, l));
            }
            return yes;
        }
        // `trait A = B + C;`
        if self.is_alias(d) {
            let b = self.super_bounds(d);
            let from = self.i.pending.len();
            self.need_all(&b, args);
            more.extend(self.i.pending.drain(from..));
            return yes;
        }
        let l = &self.lang;
        if d == l.tuple_trait {
            return if matches!(k, Kind::Tuple(_)) { yes } else { Some(Answer::No) };
        }
        if d == l.fn_ptr_trait {
            return if matches!(k, Kind::FnPtr(..)) { yes } else { Some(Answer::No) };
        }
        if d == l.fn_addr_trait {
            return if matches!(k, Kind::FnPtr(..) | Kind::FnDef(..)) { yes } else { Some(Answer::No) };
        }
        if d == l.structural_peq {
            return yes;
        }
        if d == l.unsize {
            let to = self.kind(self.t.at(args, 1));
            return Some(match (k, to) {
                (_, Kind::Var(_)) => Answer::Maybe,
                (Kind::Array(t, _), Kind::Slice(u)) if self.unify(t, u) => Answer::Yes(Because::Builtin),
                (_, Kind::Dyn(..)) => Answer::Yes(Because::Builtin),
                (Kind::Adt(x, a), Kind::Adt(y, b)) if x == y && a.1 > 0 => {
                    let pair = [self.t.at(a, a.1 as usize - 1), self.t.at(b, b.1 as usize - 1)];
                    let pair = self.t.list(&pair);
                    more.push(Need::Trait(d, pair));
                    Answer::Yes(Because::Builtin)
                }
                _ => Answer::No,
            });
        }
        if d == l.future_trait
            && let Some(t) = self.output_of(k)
        {
            return Some(Answer::Yes(Because::Call(t)));
        }
        let l = &self.lang;
        if [l.async_fn, l.async_fn_mut, l.async_fn_once].contains(&d) {
            let (params, ret) = self.callable(k)?;
            let tuple = self.t.make(Kind::Tuple(params));
            let given = self.t.at(args, 1);
            if !self.unify(given, tuple) {
                return Some(Answer::No);
            }
            let l = self.t.list(&[ret]);
            more.push(Need::Trait(self.lang.future_trait, l));
            return Some(Answer::Yes(Because::Call(ret)));
        }
        None
    }
}

impl Cx<'_> {
    pub fn var_count(&self) -> u32 {
        self.i.vars.len() as u32
    }
}
