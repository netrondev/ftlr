//! Functions that the language makes: tables of trait objects, glue, and functions as values.

use crate::{Need, Tri};
use std::collections::BTreeSet;
use std::rc::Rc;

use ftl_ir::{Callee, Data, DataReloc, Function, Op, Param, Sig, Sym, Ty as I};
use ftl_syntax::Kind as K;
use ftl_types::items::Bounds;
use ftl_types::tree::{Id, Pid, Tree};
use ftl_types::ty::*;

use crate::body::{F, Place, Step, Val};
use crate::{Abi, Item, Low, Target};

/// What a place in a table of methods has, after the glue, size and alignment.
#[derive(Clone, Copy, Debug)]
pub enum Slot {
    /// A method, and the arguments of its trait.
    Method(u32, List),
    /// Nothing that can be called.
    Empty(u32),
    /// The table for a trait that this one needs.
    Super(Ty),
}

/// What the body of a function comes from.
pub struct Source {
    tree: Rc<Tree>,
    pub args: List,
    params: Vec<(Pid, Ty)>,
    pub ret: Ty,
    root: Id,
    closure: Option<Ty>,
}

impl<'a> Low<'a> {
    pub fn method(&self, tr: u32, name: &str) -> u32 {
        self.c.items(tr).find(|&m| self.c.r.defs[m as usize].kind == K::Fn && self.name_of(m) == name).unwrap_or(0)
    }
    pub fn variant_index(&self, d: u32) -> u32 {
        self.variants(self.c.r.defs[d as usize].parent).iter().position(|&v| v == d).unwrap_or(0) as u32
    }
    /// The type that a function gives for certain arguments.
    pub fn result(&mut self, d: u32, args: List) -> Ty {
        let s = self.c.sig(d);
        self.mono(s.ret, args)
    }
    pub fn params(&mut self, d: u32, args: List) -> Vec<Ty> {
        let all = if self.takes_list(d) { self.c.given(d) } else { self.c.sig(d).params.clone() };
        all.into_iter().map(|t| self.mono(t, args)).collect()
    }
    /// Whether it is a function of ours that takes any number of arguments: `mut ap: ...`
    pub fn takes_list(&mut self, d: u32) -> bool {
        self.c.sig(d).variadic && !self.is_foreign(d)
    }
    /// How a function is called.
    pub fn sig_of(&mut self, first: usize, params: &[Ty], ret: Ty) -> Sig {
        let mut s = Sig::default();
        match self.layout(ret).abi {
            Abi::None => {}
            Abi::One(i) => s.rets.push(i),
            Abi::Two(a, b, _) => s.rets.extend([a, b]),
            Abi::Memory => s.params.push(Param::Val(I::I64)),
        }
        for _ in 0..first {
            s.params.push(Param::Val(I::I64));
        }
        for &t in params {
            match self.layout(t).abi {
                Abi::None => {}
                Abi::One(i) => s.params.push(Param::Val(i)),
                Abi::Two(a, b, _) => s.params.extend([Param::Val(a), Param::Val(b)]),
                Abi::Memory => s.params.push(Param::Val(I::I64)),
            }
        }
        s
    }
    pub fn const_sym(&mut self, d: u32, args: List) -> Sym {
        let of = self.c.around(d);
        if of != 0
            && self.c.r.defs[of as usize].kind == K::Trait
            && let Some((x, l)) = self.item_for(of, args, d)
        {
            return self.sym(Item::Const(x, l));
        }
        let def = self.c.r.defs[d as usize];
        if of != 0 && self.c.r.defs[of as usize].kind == K::Trait && def.kind == K::Const {
            let ast = self.c.r.ast(def.ast);
            if ast.list(ast.nodes[def.node as usize].a)[3] == 0 {
                let text: Vec<String> = self.c.t.get(args).to_vec().iter().map(|&t| self.c.show(t)).collect();
                self.problem(&format!("no implementation of {} for {}", self.name_of(d), text.join(", ")));
            }
        }
        self.sym(Item::Const(d, args))
    }

    pub fn source(&mut self, i: &Item) -> Option<Source> {
        Some(match *i {
            Item::Fn(d, _) if self.is_tracked(d) || self.is_async(d) => return None,
            Item::Fn(d, args) | Item::Tracked(d, args) => {
                let tree = self.c.tree(d);
                let (params, ret, root) = (tree.params.clone(), tree.ret, tree.root);
                Source { tree, args, params, ret, root, closure: None }
            }
            Item::Const(d, args) => {
                let tree = self.c.tree(d);
                let (ret, root) = (tree.ret, tree.root);
                Source { tree, args, params: vec![], ret, root, closure: None }
            }
            Item::Anon(n, args) => {
                let tree = self.c.anon_tree(n);
                let (ret, root) = (tree.ret, tree.root);
                Source { tree, args, params: vec![], ret, root, closure: None }
            }
            Item::Static(d) => {
                let tree = self.c.tree(d);
                let (ret, root) = (tree.ret, tree.root);
                Source { tree, args: EMPTY, params: vec![], ret, root, closure: None }
            }
            Item::Promoted(d, x, args) => {
                let tree = self.c.tree(d);
                let ret = tree.exprs[x as usize].ty;
                Source { tree, args, params: vec![], ret, root: x, closure: None }
            }
            Item::Closure(t) => {
                let Kind::Closure(n, args) = self.c.t.kind(t) else { return None };
                let k = &self.c.closures[n as usize];
                let (owner, list, pats, ret, root) = (k.tree, k.params, k.pats.clone(), k.ret, k.body);
                let params = pats.into_iter().zip(self.c.t.get(list).to_vec()).collect();
                Source { tree: self.c.tree(owner), args, params, ret, root, closure: Some(t) }
            }
            _ => return None,
        })
    }
    /// Whether this is a question of `std_detect` for instructions that cannot be made here.
    pub fn lacks(&self, d: u32) -> bool {
        let parent = self.c.r.defs[self.c.r.defs[d as usize].parent as usize];
        let around = self.c.r.defs[parent.parent as usize];
        const LACKS: [&str; 16] =
            ["avx512", "avx10", "amx", "vaes", "vpclmul", "gfni", "sha512", "sm3", "sm4", "avxvnni", "avxneconvert", "avxifma", "xop", "tbm", "kl", "widekl"];
        [parent, around].iter().any(|m| m.kind == K::Mod && self.c.r.s.names.get(m.name) == "__is_feature_detected")
            && LACKS.iter().any(|n| self.name_of(d).starts_with(n))
    }
    pub fn function(&mut self, i: &Item) -> Function {
        // After a crash the last of these is where it was.
        static TRACE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("FTL_TRACE").is_some());
        if *TRACE {
            eprintln!("in {}", self.name(i));
        }
        if let Item::Fn(d, _) = *i
            && self.lacks(d)
        {
            let sig = self.sig_of(0, &[], ftl_types::ty::BOOL);
            let mut f = F::new(self, sig, Rc::new(Tree::default()), EMPTY);
            let no = f.int(I::I8, 0);
            f.f.push(f.at, Op::Ret([no].into()), None);
            return f.done();
        }
        if let Item::Poll(t) = *i {
            return self.poll_function(t);
        }
        match self.source(i) {
            Some(s) => {
                let is_allocator = matches!(i, Item::Fn(d, _) if self.allocators.contains(d));
                let stops = self.unwinds && matches!(*i, Item::Fn(d, _) if self.c.stops_panics(d));
                let mut f = self.with_source(s, matches!(i, Item::Tracked(..)), stops);
                if let Item::Fn(d, _) | Item::Tracked(d, _) = *i {
                    f.inline = self.inline_of(d);
                }
                if is_allocator {
                    // A program may replace it.
                    f.inline = ftl_ir::Inline::Never;
                }
                f
            }
            None => self.shim(i),
        }
    }
    fn with_source(&mut self, s: Source, tracked: bool, stops: bool) -> Function {
        for p in &s.tree.problems {
            let (file, line, column) = self.c.r.s.place_of(p.0, p.1);
            let at = format!("{file}:{line}:{column}");
            self.problem(&format!("{at}: {}", p.2));
        }
        let ret = self.mono(s.ret, s.args);
        let types: Vec<Ty> = s.params.iter().map(|p| self.mono(p.1, s.args)).collect();
        let sig = self.sig_of((s.closure.is_some() || tracked) as usize, &types, ret);
        let mut partial = BTreeSet::new();
        for _ in 0..50 {
            let mut f = F::new(self, sig.clone(), s.tree.clone(), s.args);
            f.stops = stops;
            f.partial = std::mem::take(&mut partial);
            let mut next = 0;
            if tracked {
                let k = (f.layout(ret).abi == Abi::Memory) as u32;
                f.caller = Some(f.param(k));
                next = k + 1;
            }
            if let Some(t) = s.closure {
                let Kind::Closure(n, _) = f.kind(t) else { unreachable!() };
                let k = (f.layout(ret).abi == Abi::Memory) as u32;
                let addr = f.param(k);
                next = k + 1;
                let mut env = f.at_addr(addr, t);
                if f.l.captures_of(n).once
                    && let Some(v) = f.variable(addr, t)
                {
                    f.set_flags(v, &[], true);
                    f.own(0, v);
                    env.path = Some((v, vec![]));
                }
                f.inside = Some((n, env));
            }
            f.body(&s.params, ret, s.root, next);
            if !f.again {
                return f.done();
            }
            partial = std::mem::take(&mut f.partial);
        }
        self.problem("too many parts of variables are moved out");
        Function::new(sig)
    }
    /// A function without a body in the source: its parameters go to some call.
    fn shim(&mut self, i: &Item) -> Function {
        let mut partial = BTreeSet::new();
        for _ in 0..50 {
            if let Some(f) = self.shim_with(i, &mut partial) {
                return f;
            }
        }
        self.problem("too many parts of variables are moved out");
        Function::new(Sig::default())
    }
    /// Gives nothing if the function has to be made again, now that more is in `partial`.
    fn shim_with(&mut self, i: &Item, partial: &mut BTreeSet<(u32, Vec<Step>)>) -> Option<Function> {
        let unit = Rc::new(Tree::default());
        if let Item::ForC(d, l) = *i {
            let mut f = F::new(self, Sig::default(), unit, EMPTY);
            f.partial = std::mem::take(partial);
            f.for_c(d, l);
            *partial = std::mem::take(&mut f.partial);
            return (!f.again).then(|| f.done());
        }
        if let Item::Try = *i {
            let sig = Sig { params: vec![Param::Val(I::I64); 3], rets: vec![I::I32] };
            let mut f = F::new(self, sig, unit, EMPTY);
            f.partial = std::mem::take(partial);
            f.attempt();
            *partial = std::mem::take(&mut f.partial);
            if f.again {
                return None;
            }
            let mut f = f.done();
            f.inline = ftl_ir::Inline::Never;
            return Some(f);
        }
        let new = |l: &mut Self, first: usize, params: &[Ty], ret: Ty| l.sig_of(first, params, ret);
        // The parameters, how many plain pointers are before them, and the result.
        let (first, params, ret) = match *i {
            Item::Drop(t) => {
                let p = self.c.t.make(Kind::Ptr(true, t));
                (0, vec![p], UNIT)
            }
            Item::Clone(t) => (1, vec![], t),
            Item::Constructor(d, l) | Item::Virtual(d, l) | Item::Fn(d, l) => (0, self.params(d, l), self.result(d, l)),
            Item::ByPointer(d, l) => (1, self.params(d, l)[1..].to_vec(), self.result(d, l)),
            Item::ClosurePtr(t) => {
                let k = self.c.t.kind(t);
                let (p, r) = self.c.callable(k).unwrap();
                (0, self.c.t.get(p).to_vec(), r)
            }
            Item::Call(_, t) => {
                let k = self.c.t.kind(t);
                let (p, r) = self.called(k);
                let p = self.c.t.get(p).to_vec();
                (1, vec![self.c.t.tuple(&p)], r)
            }
            Item::Main(d) => (0, vec![I32, USIZE], if d == 0 { UNIT } else { I32 }),
            _ => (0, vec![], UNIT),
        };
        let sig = new(self, first, &params, ret);
        let mut f = F::new(self, sig, unit, EMPTY);
        f.partial = std::mem::take(partial);
        let abi = f.layout(ret).abi;
        let mut next = 0;
        let mut out = None;
        if abi == Abi::Memory {
            out = Some(f.param(0));
            next = 1;
        }
        let pointer = (first > 0).then(|| {
            next += 1;
            f.param(next - 1)
        });
        let vals: Vec<(Val, Ty)> = params.iter().map(|&t| (f.take_val(t, &mut next), t)).collect();
        let v = match *i {
            Item::Drop(t) => {
                let p = f.pointed(vals[0].0, t);
                f.glue(&p);
                Val::None
            }
            Item::Clone(t) => {
                let from = f.at_addr(pointer.unwrap(), t);
                let addr = match out {
                    Some(p) => p,
                    None => f.temp(t),
                };
                let to = f.at_addr(addr, t);
                f.clone_parts(&from, &to);
                f.load_val(addr, t)
            }
            Item::Constructor(d, _) => {
                let addr = match out {
                    Some(p) => p,
                    None => f.temp(ret),
                };
                let to = f.at_addr(addr, ret);
                let v = (f.l.c.r.defs[d as usize].kind == K::Variant).then(|| f.l.variant_index(d));
                for (k, (x, t)) in vals.into_iter().enumerate() {
                    let q = match v {
                        Some(v) => f.variant_field(&to, v, k as u32),
                        None => f.field(&to, k as u32),
                    };
                    f.store_val(q.addr, x, t);
                }
                if let Some(v) = v {
                    f.set_variant(&to, v);
                }
                f.load_val(addr, ret)
            }
            Item::Virtual(d, l) => f.call_fn(d, l, vals, ret, out),
            Item::Fn(d, l) => {
                let def = f.l.c.r.defs[d as usize];
                let s = f.location((def.ast, def.node));
                f.caller = Some(f.emit(Op::SymAddr(s), I::I64));
                f.call_fn(d, l, vals, ret, out)
            }
            Item::ByPointer(d, l) => {
                let this = f.l.params(d, l)[0];
                let mut all = vec![(f.load_val(pointer.unwrap(), this), this)];
                all.extend(vals);
                f.call_fn(d, l, all, ret, out)
            }
            Item::ClosurePtr(t) => {
                let env = f.alloca(1, 1);
                f.call_closure(Val::One(env), t, false, vals, ret, out)
            }
            Item::Call(m, t) => {
                let p = pointer.unwrap();
                let once = [f.l.c.lang.fn_once, f.l.c.lang.async_fn_once].contains(&f.l.c.around(m));
                let this = if once { (f.load_val(p, t), t) } else { (Val::One(p), ERROR) };
                let l = f.l.c.t.list(&[t, params[0]]);
                f.call_fn(m, l, vec![this, vals[0]], ret, out)
            }
            Item::Main(d) => {
                let given = f.l.result(d, EMPTY);
                let s = f.l.sym(Item::Fn(d, EMPTY));
                let main = f.emit(Op::SymAddr(s), I::I64);
                let start = f.l.c.lang.start;
                let l = f.l.c.t.list(&[given]);
                let (Val::One(n), Val::One(args)) = (vals[0].0, vals[1].0) else { unreachable!() };
                let n = f.emit(Op::Conv(ftl_ir::Conv::SExt, n), I::I64);
                let zero = f.int(I::I8, 0);
                let r = f.call_fn(start, l, vec![(Val::One(main), USIZE), (Val::One(n), ISIZE), (Val::One(args), USIZE), (Val::One(zero), U8)], ISIZE, None);
                match r {
                    Val::One(r) => Val::One(f.emit(Op::Conv(ftl_ir::Conv::Trunc, r), I::I32)),
                    v => v,
                }
            }
            _ => Val::None,
        };
        let vals = match (abi, v) {
            (Abi::Memory, Val::Mem(p)) if Some(p) != out => {
                let n = f.layout(ret).size;
                f.copy(out.unwrap(), p, n);
                vec![]
            }
            (_, Val::One(x)) => vec![x],
            (_, Val::Two(x, y)) => vec![x, y],
            _ => vec![],
        };
        f.effect(Op::Ret(vals.into()));
        *partial = std::mem::take(&mut f.partial);
        (!f.again).then(|| f.done())
    }
    /// Parameters and result of something that can be called, with nothing left to find out.
    pub fn called(&mut self, k: Kind) -> (List, Ty) {
        let Some((p, r)) = self.c.callable(k) else { return (EMPTY, ERROR) };
        let p = self.mono_list(p, EMPTY);
        (p, self.mono(r, EMPTY))
    }

    // Tables.

    pub fn slots(&mut self, object: Ty) -> Rc<Vec<Slot>> {
        if let Some(s) = self.tables.get(&object) {
            return s.clone();
        }
        let mut out = vec![];
        if let Kind::Dyn(tr, own, ..) = self.c.t.kind(object) {
            let mut l = vec![object];
            l.extend_from_slice(self.c.t.get(own));
            let l = self.c.t.list(&l);
            let all = self.c.elaborate(&Bounds { traits: vec![(tr, l)], equal: vec![] });
            for (k, &(t, l)) in all.traits.iter().enumerate() {
                let l = self.mono_list(l, EMPTY);
                for m in self.c.items(t).collect::<Vec<_>>() {
                    if self.c.r.defs[m as usize].kind == K::Fn {
                        out.push(if self.in_table(t, m) { Slot::Method(m, l) } else { Slot::Empty(m) });
                    }
                }
                if k > 0 {
                    let xs = self.c.t.get(l)[1..].to_vec();
                    let own = self.c.t.list(&xs);
                    // What associated types are has no influence on the table.
                    out.push(Slot::Super(self.c.t.make(Kind::Dyn(t, own, EMPTY, Binds::default()))));
                }
            }
        }
        let out = Rc::new(out);
        self.tables.insert(object, out.clone());
        out
    }
    /// Whether a trait object has this method.
    fn in_table(&mut self, tr: u32, m: u32) -> bool {
        let n = self.c.generics(tr).identity.len();
        let g = self.c.generics(m);
        if g.identity.len() > n {
            return false;
        }
        let this = self.c.generics(tr).identity[0];
        let sized = self.c.lang.sized;
        let def = self.c.r.defs[m as usize];
        let ast = self.c.r.ast(def.ast);
        let has_self = ast.list(ast.list(ast.nodes[def.node as usize].a)[2]).iter().any(|&p| ast.nodes[p as usize].kind == K::SelfParam);
        has_self && !self.c.bounds(m).traits.iter().any(|b| b.0 == sized && self.c.t.at(b.1, 0) == this)
    }
    /// Whether the conditions of a trait's method itself hold, as in `fn f(&self) where Self: Copy`.
    /// Nothing can call it through a table otherwise.
    fn is_possible(&mut self, m: u32, args: List) -> bool {
        let tr = self.c.around(m);
        let (all, known) = (self.c.bounds(m), self.c.bounds(tr));
        all.traits.iter().filter(|b| !known.traits.contains(b)).all(|&(d, l)| {
            let l = self.mono_list(l, args);
            self.c.holds(Need::Trait(d, l), 0) != Tri::No
        })
    }
    /// The place of a method in the table of a trait object.
    pub fn slot(&mut self, object: Ty, m: u32) -> Option<usize> {
        self.slots(object).iter().position(|s| matches!(s, Slot::Method(x, _) if *x == m)).map(|k| k + 3)
    }
    /// The place of another trait's table, if it is not the same.
    pub fn super_slot(&mut self, object: Ty, to: Ty) -> Option<usize> {
        let (Kind::Dyn(a, x, ..), Kind::Dyn(b, y, ..)) = (self.c.t.kind(object), self.c.t.kind(to)) else { return None };
        if a == b && x == y || b == 0 {
            return None;
        }
        self.slots(object)
            .iter()
            .position(|s| matches!(s, Slot::Super(t) if matches!(self.c.t.kind(*t), Kind::Dyn(c, z, ..) if c == b && z == y)))
            .map(|k| k + 3)
    }
    pub fn table(&mut self, t: Ty, object: Ty) -> Data {
        let l = self.layout(t);
        let slots = self.slots(object);
        let mut d = Data { bytes: vec![0; 24 + slots.len() * 8], align: 8, writable: false, tls: false, relocs: vec![] };
        d.bytes[8..16].copy_from_slice(&l.size.to_le_bytes());
        d.bytes[16..24].copy_from_slice(&(l.align as u64).to_le_bytes());
        if self.needs_drop(t) {
            let sym = self.sym(Item::Drop(t));
            d.relocs.push(DataReloc { at: 0, sym, addend: 0 });
        }
        for (k, s) in slots.iter().enumerate() {
            let sym = match *s {
                Slot::Empty(_) => continue,
                Slot::Super(o) => self.sym(Item::Table(t, o)),
                Slot::Method(m, l) => {
                    let mut xs = self.c.t.get(l).to_vec();
                    xs[0] = t;
                    let l = self.c.t.list(&xs);
                    if !self.is_possible(m, l) {
                        continue;
                    }
                    let by_value = self.c.sig(m).params.first().is_some_and(|&p| matches!(self.c.t.kind(p), Kind::Param(0, _)));
                    match self.target(m, l) {
                        Target::Call(m, f) => self.sym(Item::Call(m, f)),
                        Target::Poll(t) => self.sym(Item::Poll(t)),
                        _ if by_value => self.sym(Item::ByPointer(m, l)),
                        // The caller tells where it is, if the trait says so.
                        Target::Fn(d, l) if self.is_tracked(m) => self.sym(Item::Tracked(d, l)),
                        Target::Fn(d, l) => self.sym(Item::Fn(d, l)),
                        _ => {
                            self.problem("a method in a table");
                            continue;
                        }
                    }
                }
            };
            d.relocs.push(DataReloc { at: 24 + k as u64 * 8, sym, addend: 0 });
        }
        d
    }
    /// The address of a function as a value.
    pub fn function_sym(&mut self, d: u32, args: List) -> Option<Sym> {
        Some(match self.target(d, args) {
            Target::Fn(d, l) => self.sym(Item::Fn(d, l)),
            Target::Constructor(d, l) => self.sym(Item::Constructor(d, l)),
            Target::Clone(t) => self.sym(Item::Clone(t)),
            Target::Poll(t) => self.sym(Item::Poll(t)),
            Target::Virtual(d, l) | Target::Intrinsic(d, l) => self.sym(Item::Virtual(d, l)),
            Target::Call(m, t) => self.sym(Item::Call(m, t)),
        })
    }
}

impl F<'_, '_> {
    /// `catch_unwind`: the function, what it gets, and the function for the panic.
    fn attempt(&mut self) {
        let given = [self.param(0), self.param(1), self.param(2)];
        let kept = [given[1], given[2]].map(|val| {
            let ptr = self.alloca(8, 8);
            self.effect(Op::AtomicStore { ptr, val, fence: false });
            ptr
        });
        self.call_value(Callee::Ptr(given[0]), vec![(Val::One(given[1]), ERROR)], UNIT, None, false);
        let no = self.int(I::I32, 0);
        self.effect(Op::Ret([no].into()));
        if self.calm {
            return;
        }
        let held = self.start_landing(true);
        self.calm = true;
        let [data, handler] = kept.map(|p| self.emit(Op::AtomicLoad(p), I::I64));
        let x = self.load(held, I::I64);
        self.call_value(Callee::Ptr(handler), vec![(Val::One(data), ERROR), (Val::One(x), ERROR)], UNIT, None, false);
        let yes = self.int(I::I32, 1);
        self.effect(Op::Ret([yes].into()));
    }
    fn clone_parts(&mut self, from: &Place, to: &Place) {
        let f = self.l.c.lang.clone;
        let f = self.l.method(f, "clone");
        if let Kind::FnDef(..) | Kind::FnPtr(..) = self.kind(from.ty) {
            let v = self.load_val(from.addr, from.ty);
            return self.store_val(to.addr, v, to.ty);
        }
        self.scope(|s| {
            let mut made = vec![];
            for k in 0..s.field_types(from.ty).len() as u32 {
                let (x, y) = (s.field(from, k), s.field(to, k));
                let l = s.l.c.t.list(&[x.ty]);
                let v = s.call_fn(f, l, vec![(Val::One(x.addr), ERROR)], x.ty, Some(y.addr));
                if !matches!(v, Val::Mem(_)) {
                    s.store_val(y.addr, v, y.ty);
                }
                // The next one may panic.
                if let Some(v) = s.variable(y.addr, y.ty) {
                    s.set_flags(v, &[], true);
                    s.own(s.scopes.len() - 1, v);
                    made.push(v);
                }
            }
            made.into_iter().for_each(|v| s.set_flags(v, &[], false));
        });
    }
    /// Calls a function of the C library.
    pub fn library(&mut self, name: &str, args: &[ftl_ir::Value], ret: Option<I>) -> ftl_ir::Value {
        let s = self.l.sym(Item::Foreign(name.into()));
        let sig = Sig { params: args.iter().map(|&a| Param::Val(self.f.ty(a))).collect(), rets: ret.into_iter().collect() };
        let op = Op::Call { callee: Callee::Sym(s), sig: Box::new(sig), args: args.into(), pad: 0 };
        self.note(&op);
        self.f.push(self.at, op, ret)
    }
}
