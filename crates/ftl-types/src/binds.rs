//! The lifetimes that function pointers and trait objects bind themselves, as in
//! `for<'a> fn(&'a u8, &'static u8)`. All others are forgotten; these are part of a type, as
//! `TypeId` and `type_name` tell them apart.

use ftl_syntax::Kind as K;

use ftl_resolve::To;

use crate::items::Cx;
use crate::ty::Binds;

/// Where a lifetime comes from.
#[derive(Clone, Copy, PartialEq)]
enum Life {
    Free,
    /// The place of what binds it among the types around, and its number there.
    Bound(usize, u32),
}

/// What binds lifetimes: a function pointer or a trait in a `dyn`.
struct Binder {
    /// Lifetimes without a name are its own.
    elides: bool,
    count: u32,
    /// The lifetimes in the parameters, and whether they are done.
    inputs: Vec<Life>,
    result: bool,
}

/// The names that are known: those of lifetimes, and the types that an alias was given.
#[derive(Clone, Default)]
struct Names {
    lives: Vec<(u32, Life)>,
    types: Vec<(u32, u32, u32, Names)>,
}

#[derive(Default)]
struct Walk {
    binders: Vec<Binder>,
    path: String,
    /// The lifetimes that the outermost type binds, by their place in it.
    found: Vec<(String, u32)>,
    depth: u32,
}

impl Walk {
    fn step(&mut self, s: impl std::fmt::Display, f: impl FnOnce(&mut Self)) {
        use std::fmt::Write;
        let n = self.path.len();
        write!(self.path, "{s}.").unwrap();
        f(self);
        self.path.truncate(n);
    }
    fn life(&mut self, l: Life) {
        for (k, b) in self.binders.iter_mut().enumerate() {
            let known = matches!(l, Life::Bound(of, _) if of > k);
            if !b.result && !known && !b.inputs.contains(&l) {
                b.inputs.push(l);
            }
        }
        if let Life::Bound(0, n) = l {
            self.found.push((self.path.clone(), n));
        }
    }
    /// A lifetime that is not written.
    fn elided(&mut self) {
        let l = match self.binders.iter().rposition(|b| b.elides) {
            None => Life::Free,
            Some(k) => {
                let b = &mut self.binders[k];
                match b.inputs[..] {
                    [one] if b.result => one,
                    _ if b.result => Life::Free,
                    _ => {
                        b.count += 1;
                        Life::Bound(k, b.count - 1)
                    }
                }
            }
        };
        self.life(l);
    }
}

impl Cx<'_> {
    /// What the function pointer `x` binds, in a `for<..>` with the parameters `list`.
    pub(crate) fn binds_of_pointer(&mut self, a: u32, x: u32, list: u32) -> Binds {
        let mut w = Walk::default();
        self.pointer(&mut w, &Names::default(), a, x, list);
        self.binds(w)
    }
    /// The same for the traits of a `dyn`.
    pub(crate) fn binds_of_dyn(&mut self, a: u32, bounds: &[u32]) -> Binds {
        let mut w = Walk::default();
        bounds.iter().for_each(|&x| self.object(&mut w, &Names::default(), a, x));
        self.binds(w)
    }
    /// `Trait` for `dyn Trait`, in old code.
    pub(crate) fn binds_of_trait(&mut self, a: u32, path: u32) -> Binds {
        let mut w = Walk::default();
        self.object_at(&mut w, &Names::default(), a, path, 0);
        self.binds(w)
    }
    /// What a pointer to a function binds.
    pub(crate) fn binds_of_fn(&mut self, d: u32) -> Binds {
        let (def, g) = (self.r.defs[d as usize], self.generics_node(d));
        let ast = self.r.ast(def.ast);
        if def.kind != K::Fn {
            return Binds::default();
        }
        let l = ast.list(ast.nodes[def.node as usize].a);
        let mut w = Walk::default();
        let list = if g == 0 { 0 } else { ast.nodes[g as usize].a };
        let names = self.binder(&mut w, &Names::default(), def.ast, list, true);
        self.signature(&mut w, &names, def.ast, l[2], l[3]);
        self.binds(w)
    }
    fn binds(&mut self, w: Walk) -> Binds {
        use std::fmt::Write;
        if w.found.is_empty() {
            return Binds::default();
        }
        let (mut order, mut text) = (vec![], String::from(";"));
        for (at, n) in &w.found {
            let k = order.iter().position(|x| x == n).unwrap_or_else(|| {
                order.push(*n);
                order.len() - 1
            });
            write!(text, "{at}:{k};").unwrap();
        }
        let next = self.binds.len() as u32 + 1;
        let n = *self.binds.entry(text.clone()).or_insert(next);
        if n == next {
            self.binds_text.push(text);
        }
        Binds::new(n)
    }
    /// Whether the lifetime at a place of a type is one that the type binds.
    pub(crate) fn is_bound(&self, b: Binds, at: &str) -> bool {
        b.number() > 0 && self.binds_text[b.number() as usize - 1].contains(&format!(";{at}:"))
    }

    fn binder(&self, w: &mut Walk, names: &Names, a: u32, list: u32, elides: bool) -> Names {
        let ast = self.r.ast(a);
        let (mut names, k) = (names.clone(), w.binders.len());
        let mut count = 0;
        for p in if list == 0 { &[] } else { ast.list(list) }.iter().filter_map(|&p| self.r.strip(a, p)) {
            let p = ast.nodes[p as usize];
            if p.kind == K::LifetimeParam {
                names.lives.push((ast.tokens.data[p.tok as usize], Life::Bound(k, count)));
                count += 1;
            }
        }
        w.binders.push(Binder { elides, count, inputs: vec![], result: false });
        names
    }
    fn signature(&mut self, w: &mut Walk, names: &Names, a: u32, params: u32, ret: u32) {
        let ast = self.r.ast(a);
        let mut n = 0;
        let mut of_self = None;
        let params: Vec<u32> = ast.list(params).iter().filter_map(|&p| self.r.strip(a, p)).collect();
        for p in params {
            let p = ast.nodes[p as usize];
            match p.kind {
                K::Variadic => continue,
                K::SelfParam if p.b == 0 => {
                    if p.a & 1 != 0 {
                        // `&'a mut self`: the token is `self`.
                        let tok = p.tok - 1 - (p.a >> 1 & 1);
                        w.step(n, |w| match (p.a & 4 != 0).then(|| self.life_at(names, a, tok)).flatten() {
                            Some(l) => w.life(l),
                            None => w.elided(),
                        });
                    }
                    of_self = w.binders.last().and_then(|b| b.inputs.last().copied());
                }
                _ => w.step(n, |w| self.lives(w, names, a, p.b)),
            }
            n += 1;
        }
        let b = w.binders.last_mut().unwrap();
        b.result = true;
        if let Some(l) = of_self {
            b.inputs = vec![l];
        }
        if ret != 0 {
            w.step(n, |w| self.lives(w, names, a, ret));
        }
        w.binders.pop();
    }
    fn pointer(&mut self, w: &mut Walk, names: &Names, a: u32, x: u32, list: u32) {
        let n = self.r.ast(a).nodes[x as usize];
        let names = self.binder(w, names, a, list, true);
        self.signature(w, &names, a, n.a, n.b);
    }
    /// One of the traits of a `dyn`.
    fn object(&mut self, w: &mut Walk, names: &Names, a: u32, x: u32) {
        let ast = self.r.ast(a);
        let (n, list) = match ast.nodes[x as usize] {
            n if n.kind == K::ForAll => (ast.nodes[n.b as usize], n.a),
            n => (n, 0),
        };
        if n.kind == K::Bound {
            self.object_at(w, names, a, n.a, list);
        }
    }
    fn object_at(&mut self, w: &mut Walk, names: &Names, a: u32, x: u32, list: u32) {
        let ast = self.r.ast(a);
        let path = self.path_of(a, x);
        let (To::Def(d), Some(&seg)) = (self.r.at(a, path).to(), ast.list(ast.nodes[path as usize].a).last()) else { return };
        let s = ast.nodes[seg as usize];
        let call = self.is_call_form(a, seg);
        let names = self.binder(w, names, a, list, call);
        if call {
            for (k, &y) in ast.list(s.a).iter().enumerate() {
                w.step(k, |w| self.lives(w, &names, a, y));
            }
            w.binders.last_mut().unwrap().result = true;
            if s.b != 0 {
                w.step('=', |w| self.lives(w, &names, a, s.b));
            }
        } else {
            self.arguments_of(w, &names, a, seg, d);
        }
        w.binders.pop();
    }
    /// The arguments of a type or trait.
    fn arguments_of(&mut self, w: &mut Walk, names: &Names, a: u32, seg: u32, d: u32) {
        let ast = self.r.ast(a);
        let all = ast.list(ast.nodes[seg as usize].a);
        let (mut lives, mut types) = (0, 0);
        for &y in all {
            let n = ast.nodes[y as usize];
            match n.kind {
                K::Lifetime => {
                    let l = self.life_at(names, a, n.tok);
                    w.step(format_args!("'{lives}"), |w| match l {
                        Some(l) => w.life(l),
                        None => w.elided(),
                    });
                    lives += 1;
                }
                K::Assoc => {
                    let name = ast.tokens.data[n.tok as usize];
                    if n.b == 0 {
                        w.step(format_args!("={name}"), |w| self.lives(w, names, a, ast.list(n.a)[1]));
                    }
                }
                _ => {
                    w.step(types, |w| self.lives(w, names, a, y));
                    types += 1;
                }
            }
        }
        if lives == 0 {
            for k in 0..self.lifetimes(d) {
                w.step(format_args!("'{k}"), |w| w.elided());
            }
        }
    }
    /// A lifetime by its token, unless it is `'_`.
    fn life_at(&self, names: &Names, a: u32, tok: u32) -> Option<Life> {
        let t = &self.r.ast(a).tokens;
        (self.r.s.names.get(t.data[tok as usize]) != "'_").then(|| named(names, t.data[tok as usize]))
    }
    fn lives(&mut self, w: &mut Walk, names: &Names, a: u32, x: u32) {
        if x == 0 || w.depth > 60 {
            return;
        }
        w.depth += 1;
        self.lives_of(w, names, a, x);
        w.depth -= 1;
    }
    fn lives_of(&mut self, w: &mut Walk, names: &Names, a: u32, x: u32) {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Paren => self.lives(w, names, a, n.a),
            K::With => self.lives(w, names, a, n.b),
            K::Ref | K::RefMut => {
                match (n.b != 0).then(|| self.life_at(names, a, n.b)).flatten() {
                    Some(l) => w.life(l),
                    None => w.elided(),
                }
                w.step('r', |w| self.lives(w, names, a, n.a));
            }
            K::PtrConst | K::PtrMut | K::Slice | K::Array => w.step('p', |w| self.lives(w, names, a, n.a)),
            K::TupleType => {
                for (k, &y) in ast.list(n.a).iter().enumerate() {
                    w.step(k, |w| self.lives(w, names, a, y));
                }
            }
            K::FnPtr => self.pointer(w, names, a, x, 0),
            K::ForAll if ast.nodes[n.b as usize].kind == K::FnPtr => self.pointer(w, names, a, n.b, n.a),
            K::ForAll => self.lives(w, names, a, n.b),
            K::Dyn => {
                for &y in ast.list(n.a) {
                    w.step('d', |w| self.object(w, names, a, y));
                }
            }
            K::MacroCall => {
                if let Some(&b) = self.r.s.inside.get(&(a, x)) {
                    self.lives(w, names, b, self.r.ast(b).root);
                }
            }
            K::Path => self.lives_of_path(w, names, a, x),
            _ => {}
        }
    }
    fn lives_of_path(&mut self, w: &mut Walk, names: &Names, a: u32, x: u32) {
        let ast = self.r.ast(a);
        let r = self.r.at(a, x);
        if r.rest() > 0 {
            return;
        }
        let Some(&seg) = ast.list(ast.nodes[x as usize].a).last() else { return };
        match r.to() {
            To::Param(id) => {
                if let Some((_, b, y, outer)) = names.types.iter().find(|t| t.0 == id).cloned() {
                    self.lives(w, &outer, b, y);
                }
            }
            To::Def(d) => match self.r.defs[d as usize].kind {
                K::Struct | K::Enum | K::Union => self.arguments_of(w, names, a, seg, d),
                K::TypeAlias if self.around(d) == 0 => self.lives_of_alias(w, names, a, seg, d),
                _ => {}
            },
            _ => {}
        }
    }
    fn lives_of_alias(&mut self, w: &mut Walk, names: &Names, a: u32, seg: u32, d: u32) {
        let (def, g) = (self.r.defs[d as usize], self.generics_node(d));
        let of = self.r.ast(def.ast);
        let body = of.list(of.nodes[def.node as usize].a)[3];
        let ast = self.r.ast(a);
        let given: Vec<u32> = ast.list(ast.nodes[seg as usize].a).to_vec();
        let mut lives = given.iter().filter(|&&y| ast.nodes[y as usize].kind == K::Lifetime);
        let mut types = given.iter().filter(|&&y| !matches!(ast.nodes[y as usize].kind, K::Lifetime | K::Assoc));
        let mut inner = Names::default();
        for p in if g == 0 { &[] } else { of.list(of.nodes[g as usize].a) } {
            let Some(p) = self.r.strip(def.ast, *p) else { continue };
            let n = of.nodes[p as usize];
            let name = of.tokens.data[n.tok as usize];
            match n.kind {
                K::LifetimeParam => {
                    let l = lives.next().and_then(|&y| self.life_at(names, a, ast.nodes[y as usize].tok));
                    inner.lives.push((name, l.unwrap_or(Life::Free)));
                }
                _ => {
                    if let (To::Param(id), Some(&y)) = (self.r.at(def.ast, p).to(), types.next()) {
                        inner.types.push((id, a, y, names.clone()));
                    }
                }
            }
        }
        self.lives(w, &inner, def.ast, body);
    }
}

fn named(names: &Names, name: u32) -> Life {
    names.lives.iter().rev().find(|l| l.0 == name).map_or(Life::Free, |l| l.1)
}
