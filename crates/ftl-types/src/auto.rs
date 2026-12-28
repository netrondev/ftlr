//! Whether a type has a trait such as `Send` or `Freeze`, which nobody has to implement.
//!
//! What a program needs of these is taken as given: a program that rustc accepts has it. But they
//! also choose between implementations, as when sorting asks if comparing can change an element.

use ftl_resolve::Map;
use ftl_syntax::Kind as K;

use crate::infer::{Need, Tri};
use crate::items::{Bounds, Cx, key};
use crate::ty::*;

/// While one type is looked at.
#[derive(Default)]
struct Around {
    /// The types that contain it, the outermost first.
    types: Vec<(u32, Ty)>,
    /// Those of them for which a yes was assumed since the last one began, as bits.
    assumed: u128,
    /// What was found out about others on the way.
    done: Map<(u32, Ty), Tri>,
    /// The same if it relies on assumptions, which are the bits, and in the order in which it was
    /// found out. Types that contain each other would otherwise be looked at once for each way.
    open: Map<(u32, Ty), (Tri, u128)>,
    order: Vec<(u32, Ty)>,
}

impl Cx<'_> {
    /// Whether an impl, or an item of one, is out of the question for these arguments, because a type
    /// is certain not to have such a trait.
    pub fn lacks_auto(&mut self, d: u32, args: List) -> bool {
        let b = self.bounds(d);
        if !b.traits.iter().any(|t| self.autos[t.0 as usize]) {
            return false;
        }
        // The others first: they are faster to find out.
        [false, true].into_iter().any(|auto| {
            b.traits.iter().any(|&(t, l)| {
                if self.autos[t as usize] != auto || t == self.lang.sized {
                    return false;
                }
                let l = self.t.subst_list(l, args);
                if auto {
                    let this = self.t.at(l, 0);
                    return self.has_auto(t, this) == Tri::No;
                }
                let from = self.i.pending.len();
                let l = self.normalize_list(l);
                let no = self.holds(Need::Trait(t, l), 1) == Tri::No;
                self.i.pending.truncate(from);
                no
            })
        })
    }
    /// Whether a type has such a trait; `Maybe` if it is not known yet.
    pub fn has_auto(&mut self, d: u32, t: Ty) -> Tri {
        let from = self.i.pending.len();
        let r = self.auto_of(d, t, &mut Around::default());
        self.i.pending.truncate(from);
        r
    }
    fn auto_of(&mut self, d: u32, t: Ty, around: &mut Around) -> Tri {
        let t = self.normalize(t);
        let t = self.resolve(t);
        let kept = !self.t.has(t, INFER | PARAM | ALIAS | HIDDEN | CLOSURE);
        if kept && let Some(&r) = self.auto_known.get(&(d, t)) {
            return r;
        }
        if let Some(&r) = around.done.get(&(d, t)) {
            return r;
        }
        if let Some(&(r, assumed)) = around.open.get(&(d, t)) {
            around.assumed |= assumed;
            return r;
        }
        // A type that contains itself has it if nothing else in it is against that.
        if let Some(k) = around.types.iter().position(|&x| x == (d, t)) {
            around.assumed |= 1 << k;
            return Tri::Yes;
        }
        let depth = around.types.len();
        if depth > 100 {
            return Tri::Maybe;
        }
        around.types.push((d, t));
        let (outer, from) = (std::mem::take(&mut around.assumed), around.order.len());
        let r = self.auto_inner(d, t, around);
        around.types.pop();
        // A yes that relies on a type further out is none yet.
        let bit = 1 << depth;
        let own = if r == Tri::No { 0 } else { around.assumed & !bit };
        around.assumed = outer | own;
        for x in around.order.split_off(from) {
            let Some(&(found, mut assumed)) = around.open.get(&x) else { continue };
            let mut found = found;
            if assumed & bit != 0 {
                if r == Tri::No {
                    around.open.remove(&x);
                    continue;
                }
                assumed = assumed & !bit | own;
                if r == Tri::Maybe {
                    found = r;
                }
            }
            self.keep_auto(x, found, assumed, around);
        }
        self.keep_auto((d, t), r, own, around);
        r
    }
    /// Remembers an answer, for good if it relies on nothing.
    fn keep_auto(&mut self, x: (u32, Ty), r: Tri, assumed: u128, around: &mut Around) {
        if self.t.has(x.1, INFER) {
            return;
        }
        if assumed != 0 {
            around.open.insert(x, (r, assumed));
            around.order.push(x);
            return;
        }
        around.open.remove(&x);
        if r != Tri::Maybe && !self.t.has(x.1, PARAM | ALIAS | HIDDEN | CLOSURE) {
            self.auto_known.insert(x, r);
        } else {
            around.done.insert(x, r);
        }
    }
    fn auto_inner(&mut self, d: u32, t: Ty, around: &mut Around) -> Tri {
        let k = self.t.kind(t);
        match k {
            Kind::Var(_) | Kind::Param(..) | Kind::Assoc(..) | Kind::Error | Kind::Unknown | Kind::Anon(..) => return Tri::Maybe,
            Kind::Opaque(n, l) => {
                return match self.revealing.then(|| self.reveal(n, l)).flatten() {
                    Some(u) => self.auto_of(d, u, around),
                    None => Tri::Maybe,
                };
            }
            _ => {}
        }
        // Whoever implements it for such a type decides.
        let mut impls: Vec<u32> = self.blanket.get(&d).into_iter().flatten().copied().collect();
        impls.extend(key(k).and_then(|k| self.by_trait.get(&(d, k))).into_iter().flatten());
        let args = self.t.list(&[t]);
        if let Kind::Pat(..) = k {
            // `*const T is !null` is another type than `usize is 0..=9`.
            impls.retain(|&i| self.probe(|s| s.match_impl(i, args).is_some()));
        }
        if !impls.is_empty() {
            let mut out = Tri::No;
            for i in impls {
                let negative = self.implementation(i).negative;
                match self.probe(|s| s.auto_impl(i, args, around)) {
                    Tri::Yes if negative => return Tri::No,
                    Tri::Yes => out = Tri::Yes,
                    Tri::Maybe if out == Tri::No => out = Tri::Maybe,
                    _ => {}
                }
            }
            return out;
        }
        let parts: Vec<Ty> = match k {
            Kind::Ref(_, x) | Kind::Ptr(_, x) | Kind::Slice(x) | Kind::Array(x, _) | Kind::Pat(x, _) => vec![x],
            Kind::Tuple(l) => self.t.get(l).to_vec(),
            Kind::Adt(e, l) if e == self.lang.phantom_data => self.t.get(l).to_vec(),
            Kind::Adt(e, l) => {
                let of = match self.r.defs[e as usize].kind {
                    K::Enum => self.items(e).filter(|&v| self.r.defs[v as usize].kind == K::Variant).collect(),
                    _ => vec![e],
                };
                let mut all = vec![];
                for v in of {
                    let fields = self.fields(v);
                    all.extend(fields.iter().map(|f| self.t.subst(f.ty, l)));
                }
                all
            }
            Kind::Dyn(e, own, others, _) => {
                let mut first = vec![t];
                first.extend_from_slice(self.t.get(own));
                let first = self.t.list(&first);
                let own = self.autos_of(others).into_iter().any(|x| matches!(self.t.kind(x), Kind::Name(n) if n == d));
                let has = own || self.elaborate(&Bounds { traits: vec![(e, first)], equal: vec![] }).traits.iter().any(|b| b.0 == d);
                return if has { Tri::Yes } else { Tri::No };
            }
            // What it captures is not known here. Without `Freeze` no one relies on anything.
            Kind::Closure(..) => return if d == self.lang.freeze { Tri::No } else { Tri::Maybe },
            Kind::Foreign(_) => return Tri::No,
            _ => return Tri::Yes,
        };
        let mut out = Tri::Yes;
        for x in parts {
            match self.auto_of(d, x, around) {
                Tri::No => return Tri::No,
                Tri::Maybe => out = Tri::Maybe,
                Tri::Yes => {}
            }
        }
        out
    }
    /// Whether an impl of such a trait is about a type, with all it asks for.
    fn auto_impl(&mut self, i: u32, args: List, around: &mut Around) -> Tri {
        let Some(own) = self.match_impl(i, args) else { return Tri::No };
        let b = self.bounds(i);
        let mut out = Tri::Yes;
        for &(t, l) in &b.traits {
            if t == self.lang.sized {
                continue;
            }
            let l = self.t.subst_list(l, own);
            let r = if self.autos[t as usize] {
                let this = self.t.at(l, 0);
                self.auto_of(t, this, around)
            } else {
                let l = self.normalize_list(l);
                self.holds(Need::Trait(t, l), 1)
            };
            match r {
                Tri::No => return Tri::No,
                Tri::Maybe => out = Tri::Maybe,
                Tri::Yes => {}
            }
        }
        out
    }
}
