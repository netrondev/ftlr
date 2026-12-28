//! Code that waits: `async` functions, blocks and closures.
//!
//! The value of one is its frame: what it captured, how far it is, and what it keeps while it
//! waits. Its only function is `poll`, which also destroys it if there is no context. How large
//! the frame is comes out only when that function is made, so its layout asks for that.

use std::collections::BTreeSet;
use std::rc::Rc;

use ftl_ir::{Callee, Cmp, Function, Op, Ty as I, Value as V};
use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::tree::{Future, Id};
use ftl_types::ty::*;

use crate::body::{F, Place, Val};
use crate::layout::{Layout, Repr};
use crate::{Abi, Item, Low};

/// While the body of a future is written.
pub struct Poll {
    /// The context, or 0.
    cx: V,
    /// `Poll<Output>`, and where it goes if it is returned in memory.
    ty: Ty,
    out: Option<V>,
    /// The memory that what comes next may still need.
    pub live: Vec<V>,
    /// All that is large enough to share its place in the frame with other memory.
    pub made: Vec<V>,
    /// Memory whose value was held for a call.
    pub free: Vec<V>,
    /// The variable for each captured value that has to be destroyed.
    pub vars: Vec<Option<u32>>,
}

/// How large a future is depends on the futures in it, and these may box one like the first. While
/// that one is open, what asks for its size gets a wrong one. All that used it is unsure until the
/// outermost of those that depend on each other is done, and is then worked out again, together.
pub struct Futures {
    /// Those whose frames are being worked out.
    open: Vec<Ty>,
    /// The outermost of them whose size was used by what is made now, by its place in `open`.
    used: usize,
    /// Layouts for which such a size was used, which one, and in the order in which they were made.
    unsure: std::collections::HashMap<Ty, usize>,
    order: Vec<Ty>,
    /// Layouts made while a group is worked out again.
    since: Vec<Ty>,
    again: usize,
    /// Their functions, until somebody needs them.
    made: std::collections::HashMap<Ty, Function>,
}

/// None of the open ones.
const NONE: usize = usize::MAX;

impl Default for Futures {
    fn default() -> Self {
        Futures { open: vec![], used: NONE, unsure: Default::default(), order: vec![], since: vec![], again: 0, made: Default::default() }
    }
}

impl Futures {
    /// Notes that a layout is used that was known before.
    pub fn uses(&mut self, t: Ty) {
        if !self.unsure.is_empty()
            && let Some(&k) = self.unsure.get(&t)
        {
            self.used = self.used.min(k);
        }
    }
    /// Before a layout is made: starts to note what it uses, and gives what was noted before.
    pub fn begin(&mut self) -> usize {
        std::mem::replace(&mut self.used, NONE)
    }
}

/// The number at the start of what follows the captured values. See `ftl_opt::split`.
const DONE: u64 = 1;

impl Low<'_> {
    /// What kind of code a type is the future of.
    pub fn future_of(&self, t: Ty) -> Option<Future> {
        let Kind::Closure(n, _) = self.c.t.kind(t) else { return None };
        Some(self.c.closures[n as usize].future).filter(|&f| f != Future::No)
    }
    pub fn is_async(&self, d: u32) -> bool {
        let def = self.c.r.defs[d as usize];
        if def.kind != K::Fn {
            return false;
        }
        let ast = self.c.r.ast(def.ast);
        ast.list(ast.nodes[def.node as usize].a)[5] & qual::ASYNC != 0
    }
    /// The captured values, and where the state is and of which type.
    fn head(&mut self, t: Ty) -> (Layout, (u64, I)) {
        let Kind::Closure(n, _) = self.c.t.kind(t) else { unreachable!() };
        let tree = self.c.tree(self.c.closures[n as usize].tree);
        let many = tree.exprs.iter().filter(|x| matches!(x.e, ftl_types::tree::E::Await(_))).count() > 100;
        let ty = if many { I::I32 } else { I::I8 };
        let f: Vec<Ty> = self.captures(t).iter().map(|c| c.ty).collect();
        let l = self.group(&f, Repr::default(), 0, 1);
        let at = l.fields.iter().zip(&f).map(|(at, &t)| at + self.layout(t).size).max().unwrap_or(0).next_multiple_of(ty.size() as u64);
        (l, (at, ty))
    }
    pub fn future_layout(&mut self, t: Ty) -> Layout {
        if let Some(k) = self.futures.open.iter().position(|&x| x == t) {
            self.futures.used = self.futures.used.min(k);
            let (mut l, at) = self.head(t);
            (l.abi, l.niche, l.never) = (Abi::Memory, None, false);
            l.align = l.align.max(at.1.size());
            l.size = (at.0 + at.1.size() as u64).next_multiple_of(l.align as u64);
            return l;
        }
        let (depth, from) = (self.futures.open.len(), self.futures.order.len());
        self.futures.open.push(t);
        let (f, l) = self.frame(t);
        self.futures.open.pop();
        if self.futures.used == NONE {
            self.futures.made.insert(t, f);
            return l;
        }
        if self.futures.used < depth {
            // What used this one depends on the outer one as well.
            for u in &self.futures.order[from..] {
                self.futures.unsure.insert(*u, self.futures.used);
            }
            return l;
        }
        // Nothing here depends on what is around.
        let mut group = vec![t];
        self.layouts.insert(t, Rc::new(l));
        for u in self.futures.order.split_off(from) {
            self.futures.unsure.remove(&u);
            if self.future_of(u).is_some() {
                group.push(u);
            } else {
                self.layouts.remove(&u);
            }
        }
        self.futures.used = NONE;
        self.settle(&group);
        Layout::clone(&self.layouts[&t])
    }
    /// Works out futures that depend on each other until their layouts stay the same, which takes one
    /// round if the first ones were right, and one more for each time that one is in the next.
    fn settle(&mut self, group: &[Ty]) {
        let from = self.futures.since.len();
        self.futures.again += 1;
        for round in 0.. {
            let mut same = true;
            for &t in group {
                let (f, l) = self.frame(t);
                if *self.layouts[&t] != l {
                    same = false;
                    self.layouts.insert(t, Rc::new(l));
                }
                self.futures.made.insert(t, f);
            }
            if same {
                break;
            }
            for u in self.futures.since.split_off(from) {
                self.layouts.remove(&u);
            }
            if round > group.len() {
                self.problem("a future that contains itself");
                break;
            }
        }
        self.futures.again -= 1;
        if self.futures.again == 0 {
            self.futures.since.clear();
        }
    }
    /// The function of a future, and its layout as far as the ones in it are known.
    fn frame(&mut self, t: Ty) -> (Function, Layout) {
        let (mut l, at) = self.head(t);
        (l.abi, l.niche, l.never) = (Abi::Memory, None, false);
        let (f, size, align) = self.poll_body(t, at);
        l.align = l.align.max(at.1.size()).max(align);
        l.size = size.next_multiple_of(l.align as u64);
        (f, l)
    }
    /// Remembers a layout that was just made; `before` is what `Futures::begin` gave.
    pub fn keep_layout(&mut self, t: Ty, l: &Rc<Layout>, before: usize) {
        let is_future = self.future_of(t).is_some();
        let f = &mut self.futures;
        let used = f.used;
        f.used = used.min(before);
        if f.open.contains(&t) {
            return;
        }
        if used != NONE {
            f.unsure.insert(t, used);
            f.order.push(t);
        }
        if f.again > 0 && !is_future {
            f.since.push(t);
        }
        self.layouts.insert(t, l.clone());
    }
    pub fn poll_function(&mut self, t: Ty) -> Function {
        self.layout(t);
        match self.futures.made.remove(&t) {
            Some(f) => f,
            None => self.frame(t).0,
        }
    }
    /// The type that `poll` gives.
    fn poll_type(&mut self, t: Ty) -> Ty {
        let m = self.method(self.c.lang.future_trait, "poll");
        let l = self.c.t.list(&[t]);
        self.result(m, l)
    }
    /// The function, and the size and alignment of the frame.
    fn poll_body(&mut self, t: Ty, at: (u64, I)) -> (Function, u64, u32) {
        let Kind::Closure(n, args) = self.c.t.kind(t) else { unreachable!() };
        let k = &self.c.closures[n as usize];
        let (number, mut root, mut pats, future, ret) = (k.tree, k.body, k.pats.clone(), k.future, k.ret);
        let tree = self.c.tree(number);
        if future == Future::Fn {
            root = tree.root;
            pats = tree.params.iter().map(|p| p.0).collect();
        }
        for p in &tree.problems {
            let (file, line, column) = self.c.r.s.place_of(p.0, p.1);
            self.problem(&format!("{file}:{line}:{column}: {}", p.2));
        }
        let ret = self.mono(ret, args);
        let ty = self.poll_type(t);
        let sig = self.sig_of(2, &[], ty);
        let k = (self.layout(ty).abi == Abi::Memory) as u32;
        let mut partial = BTreeSet::new();
        for _ in 0..50 {
            let mut f = F::new(self, sig.clone(), tree.clone(), args);
            f.partial = std::mem::take(&mut partial);
            let out = (k > 0).then(|| f.param(0));
            let (me, cx) = (f.param(k), f.param(k + 1));
            f.poll = Some(Poll { cx, ty, out, live: vec![], made: vec![], free: vec![], vars: vec![] });
            f.poll_all(me, t, at, future, &pats, ret, root);
            if f.again {
                partial = std::mem::take(&mut f.partial);
                continue;
            }
            let mut f = f.done();
            let (size, align) = ftl_opt::split(&mut f, k, k + 1, at);
            return (f, size, align);
        }
        self.problem("too many parts of variables are moved out");
        (Function::new(sig), at.0 + 4, 4)
    }
}

impl F<'_, '_> {
    /// How much memory there is that may be needed later, and how much there was in all.
    pub fn live(&self) -> (usize, usize) {
        self.poll.as_ref().map_or((0, 0), |p| (p.live.len(), p.made.len()))
    }
    /// Notes that other memory can be in the place of this from here on.
    fn gone(&mut self, of: &[V]) {
        if self.is_dead() {
            return;
        }
        for &v in of {
            if matches!(self.f.inst(v).op, Op::Alloca { size, .. } if size > ftl_opt::OWN) {
                self.f.push(self.at, Op::Gone(v), None);
            }
        }
    }
    /// Nobody needs the memory that came after that any more.
    pub fn forget(&mut self, from: (usize, usize)) {
        if let Some(p) = &mut self.poll {
            p.live.truncate(from.0);
            // Also what was forgotten before, as a `break` may have come around that.
            let all = p.made[from.1..].to_vec();
            self.gone(&all);
        }
    }
    /// The same, but the result is there.
    pub fn forget_but(&mut self, from: (usize, usize), v: Val) {
        let kept = if let Val::Mem(p) = v { Some(self.known.base_of(p).0) } else { None };
        if let Some(p) = &mut self.poll {
            let mut k = 0;
            p.live.retain(|x| {
                k += 1;
                k <= from.0 || Some(*x) == kept
            });
            let all: Vec<V> = p.made[from.1..].iter().copied().filter(|&x| Some(x) != kept).collect();
            self.gone(&all);
        }
    }
    /// A call took these values; the memory that only had one of them is free.
    pub fn taken(&mut self, vals: &[V]) {
        for &p in vals {
            let base = self.known.base_of(p).0;
            let named = |s: &Self, a: V| s.known.base_of(a).0 == base;
            let Some(f) = &self.poll else { return };
            let free = f.free.contains(&base);
            if free || !self.locals.values().any(|l| named(self, l.0.addr)) && !self.scopes.iter().flatten().any(|&v| named(self, self.vars[v as usize].addr)) {
                self.poll.as_mut().unwrap().live.retain(|&x| x != base);
                self.gone(&[base]);
            }
        }
    }
    pub fn set_state(&mut self, p: V, t: Ty, to: u64) {
        let (at, ty) = self.l.head(t).1;
        let q = self.offset(p, at);
        let x = self.int(ty, to);
        self.store(q, x);
    }
    /// The future of an `async fn`, or of a closure, from what it keeps.
    pub fn new_future(&mut self, t: Ty, vals: Vec<(Val, Ty)>, to: Option<V>) -> Val {
        let addr = match to {
            Some(p) => p,
            None => self.temp(t),
        };
        let p = self.at_addr(addr, t);
        for (k, (v, u)) in vals.into_iter().enumerate() {
            let q = self.field(&p, k as u32);
            self.store_val(q.addr, v, u);
        }
        self.set_state(addr, t, 0);
        Val::Mem(addr)
    }
    /// A call of an `async` closure at `p`, which belongs to the call if `once`.
    pub fn future_of_closure(&mut self, p: V, ft: Ty, once: bool, mut vals: Vec<(Val, Ty)>, t: Ty, to: Option<V>) -> Val {
        let own = once || !self.l.needs_drop(ft) && !self.l.captures(ft).iter().any(|c| c.how == crate::capture::How::Value);
        let env = if own { self.load_val(p, ft) } else { Val::None };
        let at = if own { self.word(0) } else { p };
        if own {
            vals.push((env, ft));
            vals.push((Val::One(at), USIZE));
            return self.new_future(t, vals, to);
        }
        let n = vals.len() as u32;
        let v = self.new_future(t, vals, to);
        let Val::Mem(addr) = v else { unreachable!() };
        let q = self.at_addr(addr, t);
        let q = self.field(&q, n + 1);
        self.store(q.addr, at);
        v
    }
    pub fn drop_future(&mut self, p: &Place) {
        let s = self.l.sym(Item::Poll(p.ty));
        let ty = self.l.poll_type(p.ty);
        let none = self.word(0);
        self.call_value(Callee::Sym(s), vec![(Val::One(p.addr), USIZE), (Val::One(none), USIZE)], ty, Some(none), false);
    }
    /// Returns where nobody looks at the result.
    fn return_any(&mut self) {
        let types = self.f.sig.rets.clone();
        let vals: Vec<V> = types.into_iter().map(|t| self.f.push(self.at, Op::Undef, Some(t))).collect();
        self.effect(Op::Ret(vals.into()));
    }
    fn poll_result(&mut self, variant: u32, value: Option<V>, ret: Ty) -> Vec<V> {
        let (ty, out) = self.poll.as_ref().map(|p| (p.ty, p.out)).unwrap();
        let before = self.live();
        let addr = match out {
            Some(p) => p,
            None => self.temp(ty),
        };
        self.forget(before);
        let p = self.at_addr(addr, ty);
        if let Some(v) = value {
            let q = self.variant_field(&p, variant, 0);
            let v = self.load_val(v, ret);
            self.store_val(q.addr, v, ret);
        }
        self.set_variant(&p, variant);
        if out.is_some() {
            return vec![];
        }
        match self.load_val(addr, ty) {
            Val::One(x) => vec![x],
            Val::Two(x, y) => vec![x, y],
            _ => vec![],
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn poll_all(&mut self, me: V, t: Ty, (at, number): (u64, I), future: Future, pats: &[Id], ret: Ty, root: Id) {
        let Kind::Closure(n, _) = self.kind(t) else { unreachable!() };
        let cx = self.poll.as_ref().unwrap().cx;
        let state = self.offset(me, at);
        let now = self.load(state, number);
        let zero = self.int(number, 0);
        let is = self.cmp(Cmp::Ne, now, zero);
        let (over, go) = (self.new_block(), self.new_block());
        self.cond_br(is, over, go);
        // Destroyed at the end, or polled again.
        self.at = over;
        let none = self.word(0);
        let is = self.cmp(Cmp::Eq, cx, none);
        let (gone, loud) = (self.new_block(), self.new_block());
        self.cond_br(is, gone, loud);
        self.at = gone;
        self.return_any();
        self.at = loud;
        let done = self.int(number, DONE);
        let is = self.cmp(Cmp::Eq, now, done);
        let (first, second) = (self.new_block(), self.new_block());
        self.cond_br(is, first, second);
        for (b, why) in [(first, "completion"), (second, "panicking")] {
            self.at = b;
            let s = format!("`async fn` resumed after {why}");
            let p = self.sym(Item::Bytes(s.as_bytes().into()));
            let n = self.word(s.len() as u64);
            let f = self.l.c.lang.panic;
            self.call_fn(f, EMPTY, vec![(Val::Two(p, n), ERROR)], NEVER, None);
        }

        self.at = go;
        let runs = self.int(number, ftl_opt::RUNS);
        self.store(state, runs);
        let env = self.at_addr(me, t);
        let types = self.field_types(t);
        let mut places = vec![];
        let inner = matches!(future, Future::Closure(_));
        for (k, &ty) in types[..types.len() - 2 * inner as usize].iter().enumerate() {
            let mut q = self.field(&env, k as u32);
            let var = self.variable(q.addr, ty);
            if let Some(v) = var {
                self.set_flags(v, &[], true);
                self.own(0, v);
                q.path = Some((v, vec![]));
            }
            if future == Future::Block {
                self.poll.as_mut().unwrap().vars.push(var);
            }
            places.push(q);
        }
        match future {
            Future::Block => self.inside = Some((n, env)),
            Future::Closure(of) => {
                let k = types.len() as u32 - 2;
                let (mut own, at) = (self.field(&env, k), self.field(&env, k + 1));
                let there = self.load(at.addr, I::I64);
                let none = self.word(0);
                let is = self.cmp(Cmp::Eq, there, none);
                if let Some(v) = self.variable(own.addr, own.ty) {
                    let (yes, no) = (self.new_block(), self.new_block());
                    self.cond_br(is, yes, no);
                    self.at = yes;
                    self.set_flags(v, &[], true);
                    self.br(no);
                    self.at = no;
                    self.own(0, v);
                    own.path = Some((v, vec![]));
                }
                own.addr = self.emit(Op::Select { cond: is, t: own.addr, f: there }, I::I64);
                self.inside = Some((of, own));
            }
            _ => {}
        }
        let none = self.word(0);
        let is = self.cmp(Cmp::Eq, cx, none);
        let (gone, go) = (self.new_block(), self.new_block());
        self.cond_br(is, gone, go);
        self.at = gone;
        self.leave(0);
        self.return_any();
        self.at = go;

        // A part of the result may be there already when it waits for the next one.
        let slot = (self.layout(ret).abi != Abi::None).then(|| self.temp(ret));
        let out = self.new_block();
        self.ret = Some((out, slot));
        if future != Future::Block {
            for (&p, place) in pats.iter().zip(places) {
                self.bind_param(0, p, place);
            }
        }
        self.scope(|s| match slot {
            Some(p) => _ = s.all_of(root, Some(p)),
            None => _ = s.value(root),
        });
        self.leave(0);
        if self.is_reached(out) {
            self.br(out);
            self.at = out;
        }
        let state = self.offset(me, at);
        let done = self.int(number, DONE);
        self.store(state, done);
        let vals = match slot {
            Some(p) => self.poll_result(0, Some(p), ret),
            None => self.poll_result(0, None, ret),
        };
        self.effect(Op::Ret(vals.into()));
    }
    /// `.await`: polls until there is a result, and gives back `Pending` as long as there is none.
    pub fn wait(&mut self, x: Id, t: Ty, to: Option<V>) -> Val {
        let Some(cx) = self.poll.as_ref().map(|p| p.cx) else {
            self.problem("`.await` outside of `async`");
            self.trap();
            return self.anything(t);
        };
        self.joined(t, to, |s, to| {
            // What it refers to is there until the end of the statement.
            let ft = s.ty(x);
            let p = s.temp(ft);
            s.into(x, p);
            s.scope(|s| {
                if let Some(v) = s.variable(p, ft) {
                    s.set_flags(v, &[], true);
                    let depth = s.scopes.len() - 1;
                    s.own(depth, v);
                }
                if s.is_dead() {
                    return;
                }
                let (top, wait, gone, go) = (s.new_block(), s.new_block(), s.new_block(), s.new_block());
                s.br(top);
                s.at = top;
                let outer = s.begin_loop();
                let ty = s.l.poll_type(ft);
                let addr = s.temp(ty);
                let m = s.l.method(s.l.c.lang.future_trait, "poll");
                let l = s.l.c.t.list(&[ft]);
                let v = s.call_fn(m, l, vec![(Val::One(p), ERROR), (Val::One(cx), ERROR)], ty, Some(addr));
                if !matches!(v, Val::Mem(_)) {
                    s.store_val(addr, v, ty);
                }
                let got = s.at_addr(addr, ty);
                let is = s.is_variant(&got, 0);
                s.cond_br(is, go, wait);
                s.at = wait;
                if !s.is_dead() {
                    let vals = s.poll_result(1, None, t);
                    let live: Vec<V> = s.poll.as_ref().unwrap().live.iter().copied().filter(|&v| v != addr).collect();
                    let b = s.at;
                    s.f.push(b, Op::Suspend { vals: vals.into(), live: live.into(), resume: top, drop: gone }, None);
                    s.begin(gone);
                    s.leave(0);
                    s.return_any();
                }
                s.end_loop(outer);
                s.at = go;
                let q = s.variant_field(&got, 0, 0);
                let v = s.load_val(q.addr, t);
                s.store_val(to, v, t);
                s.poll.as_mut().unwrap().live.retain(|&v| v != addr);
                s.gone(&[addr]);
            });
            s.poll.as_mut().unwrap().live.retain(|&v| v != p);
            s.gone(&[p]);
        })
    }
}
