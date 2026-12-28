//! What items say: generics, bounds, signatures, fields and impls. Each is read when first needed.

use std::rc::Rc;

use ftl_expand::rules::text_of;
use ftl_resolve::{Map, Resolver, To};
use ftl_syntax::Kind as K;
use ftl_syntax::lex::{IDENT, NUMBER, TEXT, kw};
use ftl_syntax::parse::qual;

use crate::infer::Infer;
use crate::tree::{Closure, Future};
use crate::ty::*;

#[derive(Default)]
pub struct Generics {
    /// How many come from the impl or trait around it, with `Self` of a trait.
    pub parent: usize,
    pub own: Vec<Generic>,
    /// All of them as their own arguments.
    pub identity: Vec<Ty>,
}
#[derive(Clone, Copy)]
pub struct Generic {
    /// Node of the default, or 0.
    pub default: u32,
    pub is_const: bool,
    /// From `impl Trait` in a parameter's type.
    pub hidden: bool,
}

#[derive(Default, Clone)]
pub struct Bounds {
    /// Trait and arguments, `Self` first.
    pub traits: Vec<(u32, List)>,
    /// Associated type, its arguments, and what it is.
    pub equal: Vec<(u32, List, Ty)>,
}
pub struct Sig {
    pub params: Vec<Ty>,
    pub ret: Ty,
    /// Whether it takes any arguments after those, as `printf` does.
    pub variadic: bool,
}
pub struct Impl {
    pub of: Option<(u32, List)>,
    pub this: Ty,
    pub negative: bool,
}
pub struct Field {
    /// Node of the visibility.
    pub vis: u32,
    pub name: u32,
    pub ty: Ty,
}

/// Traits, types and functions that the language itself refers to.
macro_rules! lang {
    ($($n:ident)*) => {
        #[derive(Default)]
        #[allow(non_snake_case)]
        pub struct Lang { $(pub $n: u32),* }
        impl Lang {
            fn set(&mut self, name: &str, d: u32) {
                match name {
                    "fn" => self.call = d,
                    "fn_mut" => self.call_mut = d,
                    $(stringify!($n) => self.$n = d,)*
                    _ => {}
                }
            }
        }
    };
}
lang!(sized meta_sized pointee_sized copy clone send sync freeze unpin destruct tuple_trait discriminant_kind discriminant_type pointee_trait
    metadata_type unsize coerce_unsized dispatch_from_dyn call call_mut fn_once fn_once_output deref deref_mut deref_target index index_mut
    add sub mul div rem bitxor bitand bitor shl shr add_assign sub_assign mul_assign div_assign rem_assign bitxor_assign bitand_assign
    bitor_assign shl_assign shr_assign neg not partial_eq partial_ord Try branch from_residual into_iter iterator next into_future future_trait async_fn async_fn_mut async_fn_once async_fn_once_output call_ref_future call_once_future
    future_output Range RangeFrom RangeFull RangeInclusive RangeTo RangeToInclusive format_arguments CStr fn_ptr_trait fn_addr_trait structural_peq None manually_drop unsafe_cell unsafe_pinned owned_box phantom_data drop drop_glue start panic_impl begin_panic panic panic_fmt panic_bounds_check panic_cannot_unwind eh_personality panic_location dyn_metadata format_argument va_list);

/// How a type is written: which item's generics it sees, and what `_` and missing arguments are.
#[derive(Clone, Copy)]
pub struct In {
    pub owner: u32,
    pub body: bool,
    /// In a type, not a value: `let x: Foo` has the defaults of `Foo`, while in `Foo { .. }` its
    /// arguments are inferred.
    pub written: bool,
}

pub struct Cx<'a> {
    pub r: Resolver<'a>,
    pub t: Types,
    pub lang: Lang,
    pub i: Infer,
    generics: Vec<Option<Rc<Generics>>>,
    bounds: Vec<Option<Rc<Bounds>>>,
    item_bounds: Map<u32, Rc<Bounds>>,
    sigs: Vec<Option<Rc<Sig>>>,
    impls: Vec<Option<Rc<Impl>>>,
    fields: Map<u32, Rc<Vec<Field>>>,
    types: Map<u32, Ty>,
    /// The type of each generic parameter, by its number.
    pub params: Vec<Ty>,
    /// `impl Trait` in the types of parameters.
    hidden: Map<(u32, u32), Ty>,
    /// `impl Trait` in results: where each is, and the function.
    pub opaque: Vec<(u32, u32, u32)>,
    opaques: Map<(u32, u32), u32>,
    /// Impls of each trait by the kind of type they are for, and those for any type.
    pub by_trait: Map<(u32, u32), Vec<u32>>,
    pub blanket: Map<u32, Vec<u32>>,
    /// All impls of a trait.
    pub all_impls: Map<u32, Vec<u32>>,
    /// Functions and constants of impls without a trait, by the kind of type and name.
    pub inherent: Map<(u32, u32), Vec<u32>>,
    /// Functions and constants of traits by name.
    pub in_traits: Map<u32, Vec<u32>>,
    /// The edition of the method name that is being looked up.
    pub(crate) method_edition: u32,
    /// Bounds whose type is being read.
    busy: Vec<(u32, u32)>,
    reading: Vec<u32>,
    pub autos: Vec<bool>,
    /// Parameters and associated types with `?Sized`.
    pub maybe_unsized: Set<Ty>,
    /// The type of a struct's last field, if it may have no size.
    pub last_fields: Map<u32, Option<Ty>>,
    /// The only impl of a trait for these types, with its arguments, and what an associated type is;
    /// both where nothing is open and no parameter is involved.
    pub chosen: Map<(u32, List), (u32, List)>,
    pub projected: Map<(u32, List), Ty>,
    /// The values of constants in types.
    pub values: Map<(u32, List), Option<Ty>>,
    /// `captured_types` of closures.
    pub captured: Map<u32, Rc<Vec<Ty>>>,
    /// Types with closures of which the signature is known.
    pub settled: std::collections::HashSet<Ty, std::hash::BuildHasherDefault<ftl_resolve::Fx>>,
    /// Traits that types without parameters have.
    pub held: std::collections::HashSet<(u32, List), std::hash::BuildHasherDefault<ftl_resolve::Fx>>,
    /// Whether types without parameters have a trait such as `Send`.
    pub(crate) auto_known: Map<(u32, Ty), crate::infer::Tri>,
    /// The lifetimes that types bind, with the numbers of `Binds`.
    pub(crate) binds: Map<String, u32>,
    pub(crate) binds_text: Vec<String>,
    /// While a type is written: those around that bind lifetimes, and the place in each.
    pub(crate) around: Vec<(Binds, String)>,
    /// What each crate has in `#![feature(..)]`.
    features: Vec<Set<u32>>,
    unstable: Map<u32, u32>,
    /// How many definitions and names in format strings were taken in.
    indexed: u32,
    noted: usize,
    /// The crates that each crate depends on, itself among them, as bits.
    sees: Vec<Vec<u64>>,
    /// The crates that each one names.
    uses: Vec<Vec<usize>>,
    names: Known,
    pub output: u32,
    /// The first and last value of each pattern type; the first may be the larger one.
    pub ranges: Vec<(u128, u128)>,
    /// Constants without a name, in types: the item around, tree, node, scope, and the parameter
    /// that each is for, or `u32::MAX` for a length.
    pub anon: Vec<(u32, u32, u32, u32, u32)>,
    /// The types of constant parameters.
    const_types: Map<u32, Ty>,
    pub anon_trees: Map<u32, Rc<crate::tree::Tree>>,
    pub closures: Vec<crate::tree::Closure>,
    pub trees: Map<u32, Rc<crate::tree::Tree>>,
    /// What each `impl Trait` is.
    pub revealed: Map<u32, Ty>,
    /// Whether an `impl Trait` equals the type behind it, as when code is generated.
    pub revealing: bool,
    pub spare: Option<Box<crate::check::Body>>,
    /// Names in format strings.
    pub captures: Map<(u32, u32), Vec<(u32, ftl_resolve::Res)>>,
}

type Set<T> = std::collections::HashSet<T, std::hash::BuildHasherDefault<ftl_resolve::Fx>>;

#[derive(Default)]
struct Known {
    lang: u32,
    feature: u32,
    unstable: u32,
    repr: u32,
    legacy: u32,
    promotable: u32,
}

/// Groups types that impls are looked up by. `None` for types that can be anything.
pub fn key(t: Kind) -> Option<u32> {
    let k = |g: u32, n: u32| Some((g + 1) << 27 | n);
    match t {
        Kind::Adt(d, _) => Some(d),
        Kind::Prim(p) => k(0, p as u32),
        Kind::Ref(m, _) => k(1, m as u32),
        Kind::Ptr(m, _) => k(2, m as u32),
        Kind::Slice(_) => k(3, 0),
        Kind::Array(..) => k(4, 0),
        Kind::Tuple(l) => k(5, l.1),
        Kind::FnPtr(_, c, _) => k(6, c as u32),
        Kind::Dyn(d, ..) => k(7, d),
        Kind::Never => k(8, 0),
        Kind::Closure(n, _) => k(9, n),
        Kind::FnDef(..) => k(10, 0),
        Kind::Foreign(d) => k(11, d),
        Kind::Pat(..) => k(13, 0),
        Kind::Error
        | Kind::Param(..)
        | Kind::Assoc(..)
        | Kind::Opaque(..)
        | Kind::Var(_)
        | Kind::Const(_)
        | Kind::Wide(..)
        | Kind::Unknown
        | Kind::Anon(..)
        | Kind::Name(_) => None,
    }
}

impl<'a> Cx<'a> {
    /// Sorts the impls of all crates; their names must be resolved.
    pub fn new(r: Resolver<'a>) -> Self {
        let find = |n: &str| r.s.names.find(n.as_bytes()).unwrap_or(u32::MAX);
        let names = Known {
            lang: find("lang"),
            feature: find("feature"),
            unstable: find("unstable"),
            repr: find("repr"),
            legacy: find("rustc_legacy_const_generics"),
            promotable: find("rustc_promotable"),
        };
        let mut c = Cx {
            t: Types::default(),
            lang: Lang::default(),
            i: Infer::default(),
            generics: vec![],
            bounds: vec![],
            item_bounds: Map::default(),
            sigs: vec![],
            impls: vec![],
            fields: Map::default(),
            types: Map::default(),
            params: vec![],
            hidden: Map::default(),
            opaque: vec![],
            opaques: Map::default(),
            by_trait: Map::default(),
            blanket: Map::default(),
            all_impls: Map::default(),
            inherent: Map::default(),
            in_traits: Map::default(),
            method_edition: 2024,
            busy: vec![],
            reading: vec![],
            autos: vec![],
            maybe_unsized: Set::default(),
            last_fields: Map::default(),
            chosen: Map::default(),
            projected: Map::default(),
            values: Map::default(),
            captured: Map::default(),
            held: Default::default(),
            auto_known: Map::default(),
            settled: Default::default(),
            binds: Map::default(),
            binds_text: vec![],
            around: vec![],
            features: vec![],
            indexed: 1,
            noted: 0,
            unstable: Map::default(),
            sees: vec![],
            uses: vec![],
            names,
            output: 0,
            ranges: vec![],
            anon: vec![],
            anon_trees: Map::default(),
            closures: vec![],
            trees: Map::default(),
            revealed: Map::default(),
            revealing: false,
            const_types: Map::default(),
            spare: None,
            captures: Map::default(),
            r,
        };
        c.extend();
        c
    }
    /// Makes room for more: one `part`th of what there is.
    pub fn reserve(&mut self, part: usize) {
        self.r.reserve(part);
        self.t.reserve(part);
        self.generics.reserve(self.generics.len() / part);
        self.bounds.reserve(self.bounds.len() / part);
        self.sigs.reserve(self.sigs.len() / part);
        self.impls.reserve(self.impls.len() / part);
        self.autos.reserve(self.autos.len() / part);
        self.params.reserve(self.params.len() / part);
        self.fields.reserve(self.fields.len() / part);
        self.types.reserve(self.types.len() / part);
        self.by_trait.reserve(self.by_trait.len() / part);
        self.inherent.reserve(self.inherent.len() / part);
        self.in_traits.reserve(self.in_traits.len() / part);
        self.trees.reserve(self.trees.len() / part);
        self.closures.reserve(self.closures.len() / part);
        self.captures.reserve(self.captures.len() / part);
        if let Some(b) = &mut self.spare {
            b.locals.reserve(b.locals.len() / part);
        }
    }
    /// Takes in the crates that the resolver has since the last time, or since `new`.
    pub fn extend(&mut self) {
        let c = self;
        let revealing = std::mem::replace(&mut c.revealing, false);
        let n = c.r.defs.len();
        c.generics.resize(n, None);
        c.bounds.resize(n, None);
        c.sigs.resize(n, None);
        c.impls.resize(n, None);
        c.autos.resize(n, false);
        c.params.resize(c.r.locals.len(), ERROR);
        // A new crate may know the name of a feature that none did before.
        c.unstable.clear();
        let from = c.features.len();
        for k in from..c.r.s.crates.len() {
            let t = &c.r.s.asts[c.r.s.crates[k].root as usize].tokens;
            let mut all = Set::default();
            for k in 0..t.len() {
                if t.kind[k] == IDENT && t.data[k] == c.names.feature && t.kind[k + 1] == b'(' {
                    all.extend((k + 2..t.data[k + 1] as usize).filter(|&k| t.kind[k] == IDENT).map(|k| t.data[k]));
                }
            }
            c.features.push(all);
        }
        for k in std::mem::replace(&mut c.noted, c.r.captures.len())..c.r.captures.len() {
            let (a, x, name, r) = c.r.captures[k];
            c.captures.entry((a, x)).or_default().push((name, r));
        }
        let first = std::mem::replace(&mut c.indexed, n as u32);
        c.index(first);
        for k in from..c.r.s.crates.len() {
            // Like rustc, only what a crate names is there for it.
            let unit = &c.r.s.crates[k];
            let is_std = |d: usize| matches!(&*c.r.s.crates[d].unit.name, "std" | "core" | "alloc");
            let mut names = crate::ty::Map::<u32, Vec<usize>>::default();
            for (name, d) in unit.unit.deps.iter().filter(|d| !is_std(d.1)) {
                // Two may have the same name.
                for n in c.r.s.names.find(name.as_bytes()).into_iter().chain([c.r.s.crates[*d].itself]) {
                    names.entry(n).or_default().push(*d);
                }
            }
            let mut used: Vec<usize> = unit.unit.deps.iter().map(|d| d.1).filter(|&d| is_std(d)).collect();
            if !names.is_empty() {
                for a in unit.asts.clone() {
                    let t = &c.r.s.asts[a as usize].tokens;
                    used.extend((0..t.len()).filter(|&k| t.kind[k] == IDENT).filter_map(|k| names.get(&t.data[k])).flatten());
                }
                used.sort_unstable();
                used.dedup();
            }
            c.uses.push(used);
        }
        for k in from..c.r.s.crates.len() {
            let mut all = vec![0; c.r.s.crates.len() / 64 + 1];
            let mut todo = vec![k];
            while let Some(k) = todo.pop() {
                if all[k / 64] >> (k % 64) & 1 == 0 {
                    all[k / 64] |= 1 << (k % 64);
                    todo.extend(&c.uses[k]);
                }
            }
            c.sees.push(all);
        }
        c.revealing = revealing;
    }
    fn index(&mut self, first: u32) {
        for d in first..self.r.defs.len() as u32 {
            let def = self.r.defs[d as usize];
            if def.attrs != 0 {
                self.lang_item(d);
            }
            let ast = self.r.ast(def.ast);
            let n = ast.nodes[def.node as usize];
            if def.kind == K::Trait {
                let l = ast.list(n.a);
                self.autos[d as usize] = l[4] & qual::AUTO != 0;
                for m in self.items(d) {
                    if matches!(self.r.defs[m as usize].kind, K::Fn | K::Const) {
                        self.in_traits.entry(self.r.defs[m as usize].name).or_default().push(m);
                    }
                }
            }
            if def.kind != K::Impl {
                continue;
            }
            let l = ast.list(n.a);
            let key = self.written_key(def.ast, l[2], d);
            if l[1] == 0 {
                let Some(key) = key else { continue };
                for m in self.items(d) {
                    let name = self.r.defs[m as usize].name;
                    self.inherent.entry((key, name)).or_default().push(m);
                }
            } else if let To::Def(t) = self.r.at(def.ast, self.path_of(def.ast, l[1])).to() {
                match key {
                    Some(key) => self.by_trait.entry((t, key)).or_default().push(d),
                    None => self.blanket.entry(t).or_default().push(d),
                }
                self.all_impls.entry(t).or_default().push(d);
            }
        }
        self.output = self.lang.fn_once_output;
    }
    fn lang_item(&mut self, d: u32) {
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let t = &ast.tokens;
        let lang = &mut self.lang;
        // Some are in a `cfg_attr`.
        self.r.s.attributes(def.krate as usize, ast, def.attrs, |k| {
            if t.kind[k] == IDENT && t.data[k] == self.names.lang && t.kind[k + 1] == b'=' && t.kind[k + 2] == TEXT {
                lang.set(text_of(&self.r.s.text, t.start[k + 2]).trim_matches('"'), d);
            }
        });
    }
    /// The place after `name(` in an item's attributes.
    pub fn attribute(&self, d: u32, name: u32) -> Option<usize> {
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let t = &ast.tokens;
        let mut found = None;
        self.r.s.attributes(def.krate as usize, ast, def.attrs, |k| {
            if found.is_none() && t.kind[k] == IDENT && t.data[k] == name && t.kind[k + 1] == b'(' {
                found = Some(k + 2);
            }
        });
        found
    }
    pub fn sees(&self, krate: u32, other: u32) -> bool {
        // Those that came later are not in it.
        self.sees[krate as usize].get(other as usize / 64).is_some_and(|x| x >> (other % 64) & 1 != 0)
    }
    /// Whether an item can be used in a crate, as far as `#[unstable]` is concerned.
    pub fn is_stable(&mut self, d: u32, krate: u32) -> bool {
        let def = self.r.defs[d as usize];
        if def.krate == krate || def.attrs == 0 {
            return true;
        }
        let feature = match self.unstable.get(&d) {
            Some(&f) => f,
            None => {
                let t = &self.r.ast(def.ast).tokens;
                let f = self.attribute(d, self.names.unstable).map_or(0, |k| {
                    let end = t.data[k - 1] as usize;
                    let at = (k..end).find(|&k| t.kind[k] == IDENT && t.data[k] == self.names.feature);
                    at.and_then(|k| self.r.s.names.find(text_of(&self.r.s.text, t.start[k + 2]).trim_matches('"').as_bytes())).unwrap_or(u32::MAX)
                });
                self.unstable.insert(d, f);
                f
            }
        };
        feature == 0 || self.features[krate as usize].contains(&feature)
    }
    /// Which arguments of a function are really constants, as in `_mm_slli_epi16(a, 3)`.
    pub fn legacy_constants(&self, d: u32) -> Vec<usize> {
        if self.r.defs[d as usize].attrs == 0 {
            return vec![];
        }
        let Some(k) = self.attribute(d, self.names.legacy) else { return vec![] };
        let t = &self.r.ast(self.r.defs[d as usize].ast).tokens;
        (k..t.data[k - 1] as usize).filter(|&k| t.kind[k] == NUMBER).filter_map(|k| number(text_of(&self.r.s.text, t.start[k]))).map(|n| n as usize).collect()
    }
    /// Whether a reference to what this `const fn` gives for constants is one to a constant.
    pub fn is_promotable(&self, d: u32) -> bool {
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let mut found = false;
        if def.attrs != 0 {
            self.r.s.attributes(def.krate as usize, ast, def.attrs, |k| found |= ast.tokens.kind[k] == IDENT && ast.tokens.data[k] == self.names.promotable);
        }
        found
    }
    /// The type of an enum's discriminants.
    pub fn discriminant(&self, d: u32) -> Ty {
        if self.r.defs[d as usize].kind != K::Enum {
            return U8;
        }
        let t = &self.r.ast(self.r.defs[d as usize].ast).tokens;
        let Some(k) = self.attribute(d, self.names.repr) else { return ISIZE };
        let given = (k..t.data[k - 1] as usize).filter(|&k| t.kind[k] == IDENT).find_map(|k| {
            let name = self.r.s.names.get(t.data[k]);
            ftl_resolve::PRIMITIVES.iter().position(|p| *p == name)
        });
        given.map_or(ISIZE, |p| prim(p as u32))
    }
    /// Whether a type that is not known otherwise has a size.
    pub fn is_sized(&mut self, t: Ty) -> bool {
        match self.t.kind(t) {
            k @ Kind::Assoc(d, _) => {
                self.alias_bounds(k);
                let args = self.identity(d);
                let own = self.t.make(Kind::Assoc(d, args));
                !self.maybe_unsized.contains(&own)
            }
            Kind::Param(_, id) if id >> 26 == 1 => false,
            _ => !self.maybe_unsized.contains(&t),
        }
    }
    /// Whether a trait is only a name for others: it has no items and no impls.
    pub fn is_alias(&self, d: u32) -> bool {
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let l = ast.list(ast.nodes[def.node as usize].a);
        l[3] == 0 && l[2] != 0 && !self.all_impls.contains_key(&d)
    }
    /// The definitions directly in an impl, trait or enum.
    pub fn items(&self, d: u32) -> impl Iterator<Item = u32> + use<> {
        let defs = &self.r.defs;
        let end = (d + 1..defs.len() as u32).find(|&k| defs[k as usize].parent != d).unwrap_or(defs.len() as u32);
        d + 1..end
    }
    pub fn item(&self, d: u32, name: u32, value: bool) -> Option<u32> {
        self.items(d).find(|&m| {
            let m = &self.r.defs[m as usize];
            m.name == name && value == (m.kind != K::TypeAlias)
        })
    }
    /// A path in brackets that a macro's type fragment left, or through `for<..>`.
    pub(crate) fn path_of(&self, a: u32, x: u32) -> u32 {
        let n = self.r.ast(a).nodes[x as usize];
        if n.kind == K::ForAll { self.path_of(a, n.b) } else { x }
    }
    fn is_self_path(&self, a: u32, x: u32) -> bool {
        let n = self.r.ast(a).nodes[x as usize];
        match n.kind {
            K::Paren => self.is_self_path(a, n.a),
            K::Path => {
                let r = self.r.at(a, x);
                matches!(r.to(), To::SelfType(_)) && r.rest() == 0
            }
            _ => false,
        }
    }
    /// `key` of a type that is not read yet.
    fn written_key(&mut self, a: u32, x: u32, owner: u32) -> Option<u32> {
        let n = self.r.ast(a).nodes[x as usize];
        let t = match n.kind {
            K::Path => match self.r.at(a, x) {
                r if r.rest() > 0 => return None,
                r => match r.to() {
                    To::Def(d) if matches!(self.r.defs[d as usize].kind, K::Struct | K::Enum | K::Union) => return Some(d),
                    To::Primitive(p) => Kind::Prim(p as u8),
                    To::Param(_) => return None,
                    _ => {
                        let t = self.ty(In { owner, body: false, written: true }, a, x);
                        self.t.kind(t)
                    }
                },
            },
            K::Ref => Kind::Ref(false, ERROR),
            K::RefMut => Kind::Ref(true, ERROR),
            K::PtrConst => Kind::Ptr(false, ERROR),
            K::PtrMut => Kind::Ptr(true, ERROR),
            K::Slice => Kind::Slice(ERROR),
            K::Array => Kind::Array(ERROR, ERROR),
            K::TupleType => Kind::Tuple(List(0, self.r.ast(a).list(n.a).len() as u32)),
            K::Never => Kind::Never,
            K::Builtin => Kind::Pat(ERROR, 0),
            _ => {
                let t = self.ty(In { owner, body: false, written: true }, a, x);
                self.t.kind(t)
            }
        };
        key(t)
    }

    // Generics.

    /// The impl or trait whose generics an item sees.
    pub fn around(&self, d: u32) -> u32 {
        let p = self.r.defs[d as usize].parent;
        if matches!(self.r.defs[p as usize].kind, K::Impl | K::Trait | K::Enum) { p } else { 0 }
    }
    pub(crate) fn generics_node(&self, d: u32) -> u32 {
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let n = ast.nodes[def.node as usize];
        match def.kind {
            K::Impl => ast.list(n.a)[0],
            K::Fn | K::Struct | K::Union | K::Enum | K::Trait | K::TypeAlias | K::Const => ast.list(n.a)[1],
            _ => 0,
        }
    }
    pub fn generics(&mut self, d: u32) -> Rc<Generics> {
        if let Some(g) = &self.generics[d as usize] {
            return g.clone();
        }
        let def = self.r.defs[d as usize];
        let mut g = Generics::default();
        let around = self.around(d);
        if around != 0 {
            let p = self.generics(around);
            g.parent = p.identity.len();
            g.identity = p.identity.clone();
        }
        if def.kind == K::Trait {
            let t = self.t.make(Kind::Param(0, 1 << 26 | d));
            g.identity.push(t);
            g.parent = 1;
        }
        let ast = self.r.ast(def.ast);
        let x = self.generics_node(d);
        let mut add = |c: &mut Self, id: u32, own: Generic| {
            let t = c.t.make(Kind::Param(g.identity.len() as u32, id));
            g.identity.push(t);
            g.own.push(own);
            t
        };
        if x != 0 {
            for &p in ast.list(ast.nodes[x as usize].a) {
                let Some(p) = self.r.strip(def.ast, p) else { continue };
                let n = ast.nodes[p as usize];
                if let To::Param(id) = self.r.at(def.ast, p).to() {
                    let t = add(self, id, Generic { default: n.b, is_const: n.kind == K::ConstParam, hidden: false });
                    self.params[id as usize] = t;
                }
            }
        }
        if def.kind == K::Fn {
            for at in self.impl_traits_of(d) {
                let id = 1 << 27 | self.hidden.len() as u32;
                let t = add(self, id, Generic { default: 0, is_const: false, hidden: true });
                self.hidden.insert(at, t);
            }
        }
        let g = Rc::new(g);
        self.generics[d as usize] = Some(g.clone());
        g
    }
    /// The places of `impl Trait` in the parameters of a function, and in the bounds of `<T: ..>`.
    fn impl_traits_of(&self, d: u32) -> Vec<(u32, u32)> {
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let mut found = vec![];
        let x = self.generics_node(d);
        let own = if x != 0 { ast.list(ast.nodes[x as usize].a) } else { &[] };
        for p in own.iter().filter_map(|&p| self.r.strip(def.ast, p)) {
            let n = ast.nodes[p as usize];
            if n.kind == K::TypeParam {
                ast.list(n.a).iter().for_each(|&y| self.impl_traits(def.ast, y, &mut found));
            }
        }
        for &p in ast.list(ast.list(ast.nodes[def.node as usize].a)[2]) {
            if let Some(p) = self.r.strip(def.ast, p) {
                self.impl_traits(def.ast, ast.nodes[p as usize].b, &mut found);
            }
        }
        found
    }
    /// Finds `impl Trait` in the type of a parameter.
    fn impl_traits(&self, a: u32, x: u32, out: &mut Vec<(u32, u32)>) {
        if x == 0 {
            return;
        }
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::ImplTrait => {
                out.push((a, x));
                // `impl Iterator<Item = impl Copy>` has two of them.
                ast.list(n.a).iter().for_each(|&y| self.impl_traits(a, y, out));
            }
            K::Dyn => ast.list(n.a).iter().for_each(|&y| self.impl_traits(a, y, out)),
            K::Bound => self.impl_traits(a, n.a, out),
            K::ForAll => self.impl_traits(a, n.b, out),
            K::Assoc => {
                self.impl_traits(a, ast.list(n.a)[1], out);
                ast.list(n.b).iter().for_each(|&y| self.impl_traits(a, y, out));
            }
            K::Ref | K::RefMut | K::PtrConst | K::PtrMut | K::Slice | K::Array => self.impl_traits(a, n.a, out),
            K::TupleType => ast.list(n.a).iter().for_each(|&y| self.impl_traits(a, y, out)),
            K::Path => {
                for &s in ast.list(n.a) {
                    ast.list(ast.nodes[s as usize].a).iter().for_each(|&y| self.impl_traits(a, y, out));
                }
            }
            K::MacroCall => {
                if let Some(&b) = self.r.s.inside.get(&(a, x)) {
                    self.impl_traits(b, self.r.ast(b).root, out);
                }
            }
            _ => {}
        }
    }
    fn param(&mut self, id: u32) -> Ty {
        self.params[id as usize]
    }
    pub fn identity(&mut self, d: u32) -> List {
        let g = self.generics(d);
        self.t.list(&g.identity)
    }

    // Bounds.

    /// The bounds that an item states, those of the impl or trait around it first. A trait's start
    /// with `Self: Trait`.
    pub fn bounds(&mut self, d: u32) -> Rc<Bounds> {
        if let Some(b) = &self.bounds[d as usize] {
            return b.clone();
        }
        let around = self.around(d);
        let mut out = Bounds::default();
        if around != 0 {
            out = (*self.bounds(around)).clone();
        }
        let def = self.r.defs[d as usize];
        self.generics(d);
        let cx = In { owner: d, body: false, written: true };
        if def.kind == K::Trait {
            let args = self.identity(d);
            out.traits.push((d, args));
        }
        for (t, a, x) in self.written_bounds(d) {
            let t = match t {
                Written::Ty(t) => t,
                Written::Node(y) => self.ty(cx, a, y),
            };
            self.bound(cx, t, a, x, &mut out);
        }
        // What an impl and its function both say is not a choice between two.
        let mut seen = Default::default();
        fn is_new<T: std::hash::Hash + Eq + Copy>(seen: &mut std::collections::HashSet<T>, x: &T) -> bool {
            seen.insert(*x)
        }
        if out.traits.len() > 1 {
            out.traits.retain(|x| is_new(&mut seen, x));
        }
        let out = Rc::new(out);
        self.bounds[d as usize] = Some(out.clone());
        out
    }
    /// Each bound of an item: the type, and the tree and node of the bound.
    fn written_bounds(&mut self, d: u32) -> Vec<(Written, u32, u32)> {
        let def = self.r.defs[d as usize];
        let a = def.ast;
        let ast = self.r.ast(a);
        let mut out = vec![];
        let x = self.generics_node(d);
        let mut each = |t: Written, list: u32| out.extend(ast.list(list).iter().map(|&b| (t, a, b)));
        if x != 0 {
            let n = ast.nodes[x as usize];
            for &p in ast.list(n.a) {
                let Some(p) = self.r.strip(a, p) else { continue };
                let m = ast.nodes[p as usize];
                if let (K::TypeParam, To::Param(id)) = (m.kind, self.r.at(a, p).to()) {
                    each(Written::Ty(self.params[id as usize]), m.a);
                }
            }
            for &w in ast.list(n.b) {
                let Some(w) = self.r.strip(a, w) else { continue };
                let m = ast.nodes[w as usize];
                if m.kind == K::Where && ast.nodes[m.a as usize].kind != K::Lifetime {
                    each(Written::Node(m.a), m.b);
                }
            }
        }
        if def.kind == K::Trait {
            let this = self.generics(d).identity[0];
            each(Written::Ty(this), ast.list(ast.nodes[def.node as usize].a)[2]);
        }
        if def.kind == K::Fn {
            for (b, x) in self.impl_traits_of(d) {
                let t = self.hidden[&(b, x)];
                let more = self.r.ast(b);
                out.extend(more.list(more.nodes[x as usize].a).iter().map(|&y| (Written::Ty(t), b, y)));
            }
        }
        out
    }
    /// Adds what the bound at `x` says about `t`.
    pub fn bound(&mut self, cx: In, t: Ty, a: u32, x: u32, out: &mut Bounds) {
        let from = self.i.pending.len();
        self.bound_of(cx, t, a, x, out);
        self.settle(cx, from);
    }
    fn bound_of(&mut self, cx: In, t: Ty, a: u32, x: u32, out: &mut Bounds) {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::ForAll => return self.bound(cx, t, a, n.b, out),
            K::Bound => {}
            _ => return,
        }
        if ast.tokens.kind[n.tok as usize] == b'?' {
            self.maybe_unsized.insert(t);
            return;
        }
        let Some((d, args)) = self.trait_ref(cx, t, a, n.a, out) else { return };
        if d == self.lang.meta_sized || d == self.lang.pointee_sized {
            self.maybe_unsized.insert(t);
        }
        out.traits.push((d, args));
    }
    /// The trait and arguments of a path, with `Self` first. What it says about associated types
    /// goes to `out`.
    pub fn trait_ref(&mut self, cx: In, t: Ty, a: u32, x: u32, out: &mut Bounds) -> Option<(u32, List)> {
        let from = self.i.pending.len();
        let r = self.trait_ref_of(cx, t, a, x, out);
        self.settle(cx, from);
        r
    }
    fn trait_ref_of(&mut self, cx: In, t: Ty, a: u32, x: u32, out: &mut Bounds) -> Option<(u32, List)> {
        let x = self.path_of(a, x);
        let ast = self.r.ast(a);
        if ast.nodes[x as usize].kind != K::Path {
            return None;
        }
        let To::Def(d) = self.r.at(a, x).to() else { return None };
        if self.r.defs[d as usize].kind != K::Trait {
            return None;
        }
        let seg = *ast.list(ast.nodes[x as usize].a).last()?;
        let s = ast.nodes[seg as usize];
        // `Fn(A) -> B`
        if self.is_call_form(a, seg) {
            let mut xs = vec![];
            for &y in ast.list(s.a) {
                xs.push(self.ty(cx, a, y));
            }
            let tuple = self.t.tuple(&xs);
            let args = self.t.list(&[t, tuple]);
            let ret = if s.b == 0 { UNIT } else { self.ty(cx, a, s.b) };
            // For `AsyncFn(A) -> B`, what its future gives.
            let l = &self.lang;
            let output = if [l.async_fn, l.async_fn_mut, l.async_fn_once].contains(&d) { l.async_fn_once_output } else { self.output };
            out.equal.push((output, args, ret));
            return Some((d, args));
        }
        let args = self.args(cx, d, a, seg, &[t]);
        for &y in ast.list(s.a) {
            let m = ast.nodes[y as usize];
            if m.kind != K::Assoc {
                continue;
            }
            let name = ast.tokens.data[m.tok as usize];
            let Some((assoc, mut refs)) = self.assoc_in(d, args, name) else { continue };
            let (path, x) = (ast.nodes[ast.list(m.a)[0] as usize], ast.list(m.a)[1]);
            if path.kind == K::Path && self.generics(assoc).identity.len() > refs.1 as usize {
                let before = self.t.get(refs).to_vec();
                refs = self.args(cx, assoc, a, *ast.list(path.a).last()?, &before);
            }
            if m.b == 0 {
                let is_type = self.r.defs[assoc as usize].kind == K::TypeAlias;
                let v = if is_type { self.ty(cx, a, x) } else { UNKNOWN };
                out.equal.push((assoc, refs, v));
            } else {
                let p = self.t.make(Kind::Assoc(assoc, refs));
                for &b in ast.list(m.b) {
                    self.bound(cx, p, a, b, out);
                }
            }
        }
        Some((d, args))
    }
    pub(crate) fn is_call_form(&self, a: u32, seg: u32) -> bool {
        let ast = self.r.ast(a);
        let s = ast.nodes[seg as usize];
        let t = &ast.tokens;
        let after = s.tok as usize + 1;
        t.kind[after] == b'(' && (s.a != 0 || s.b != 0 || t.data[after] as usize == after + 1)
    }
    /// An associated type of a trait or one that it needs, with the arguments of the trait that has it.
    pub fn assoc_in(&mut self, d: u32, args: List, name: u32) -> Option<(u32, List)> {
        if let Some(m) = self.item(d, name, false) {
            return Some((m, args));
        }
        if !self.has_assoc(d, name, &mut vec![]) {
            return None;
        }
        for (s, l) in self.supertraits(d) {
            let l = self.t.subst_list(l, args);
            // Not the bounds of its associated types: `trait Set: IntoIterator<IntoIter: Unique>`.
            if self.t.at(l, 0) != self.t.at(args, 0) {
                continue;
            }
            if let Some(x) = self.assoc_in(s, l, name) {
                return Some(x);
            }
        }
        None
    }
    /// The same without reading any types.
    fn has_assoc(&mut self, d: u32, name: u32, seen: &mut Vec<u32>) -> bool {
        if self.item(d, name, false).is_some() {
            return true;
        }
        if seen.contains(&d) {
            return false;
        }
        seen.push(d);
        self.super_paths(d).into_iter().any(|(_, _, t)| self.has_assoc(t, name, seen))
    }
    /// Bounds of a trait on `Self`: the tree, the node, and the trait.
    fn super_paths(&mut self, d: u32) -> Vec<(u32, u32, u32)> {
        let this = self.generics(d).identity[0];
        let mut out = vec![];
        for (t, a, x) in self.written_bounds(d) {
            let is_self = match t {
                Written::Ty(t) => t == this,
                Written::Node(y) => {
                    // `for<'a> Self: Mul<&'a Self>`
                    let y = self.path_of(a, y);
                    self.r.at(a, y).to() == To::SelfType(d) && self.r.at(a, y).rest() == 0
                }
            };
            if is_self && let Some(t) = self.bound_trait(a, x) {
                out.push((a, x, t));
            }
        }
        out
    }
    fn bound_trait(&self, a: u32, x: u32) -> Option<u32> {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::ForAll => self.bound_trait(a, n.b),
            K::Bound if ast.tokens.kind[n.tok as usize] != b'?' => match self.r.at(a, self.path_of(a, n.a)).to() {
                To::Def(d) if self.r.defs[d as usize].kind == K::Trait => Some(d),
                _ => None,
            },
            _ => None,
        }
    }
    /// The traits that a trait directly needs of `Self`, in terms of its own parameters.
    pub fn supertraits(&mut self, d: u32) -> Vec<(u32, List)> {
        self.super_bounds(d).traits
    }
    pub fn super_bounds(&mut self, d: u32) -> Bounds {
        let this = self.generics(d).identity[0];
        let mut out = Bounds::default();
        for (a, x, _) in self.super_paths(d) {
            if self.busy.contains(&(a, x)) {
                continue;
            }
            self.busy.push((a, x));
            self.bound(In { owner: d, body: false, written: true }, this, a, x, &mut out);
            self.busy.pop();
        }
        out
    }
    /// Bounds and what follows from them.
    pub fn elaborate(&mut self, b: &Bounds) -> Bounds {
        let mut out = b.clone();
        let mut k = 0;
        while k < out.traits.len() {
            let (d, args) = out.traits[k];
            k += 1;
            let more = self.super_bounds(d);
            for (s, l) in more.traits {
                let x = (s, self.t.subst_list(l, args));
                if !out.traits.contains(&x) {
                    out.traits.push(x);
                }
            }
            for (s, l, t) in more.equal {
                let x = (s, self.t.subst_list(l, args), self.t.subst(t, args));
                if !out.equal.contains(&x) {
                    out.equal.push(x);
                }
            }
            if out.traits.len() > 400 {
                break;
            }
        }
        out
    }
    /// The bounds of an associated type (`type A: X`) in terms of its trait's parameters, or of an
    /// `impl Trait` in those of its function.
    pub fn alias_bounds(&mut self, t: Kind) -> Rc<Bounds> {
        let id = match t {
            Kind::Assoc(d, _) => d,
            Kind::Opaque(n, _) => 1 << 31 | n,
            _ => return Rc::default(),
        };
        if let Some(b) = self.item_bounds.get(&id) {
            return b.clone();
        }
        self.item_bounds.insert(id, Rc::default());
        let mut out = Bounds::default();
        let (owner, a, list, this) = match t {
            Kind::Assoc(d, _) => {
                let def = self.r.defs[d as usize];
                let ast = self.r.ast(def.ast);
                let args = self.identity(d);
                (d, def.ast, ast.list(ast.nodes[def.node as usize].a)[2], self.t.make(Kind::Assoc(d, args)))
            }
            Kind::Opaque(n, _) => {
                let (a, x, f) = self.opaque[n as usize];
                let args = self.identity(f);
                (f, a, self.r.ast(a).nodes[x as usize].a, self.t.make(Kind::Opaque(n, args)))
            }
            _ => unreachable!(),
        };
        for &b in self.r.ast(a).list(list) {
            self.bound(In { owner, body: false, written: true }, this, a, b, &mut out);
        }
        // `where Self::A: X` in the trait.
        if let Kind::Assoc(d, _) = t {
            let tr = self.around(d);
            if tr != 0 && self.r.defs[tr as usize].kind == K::Trait {
                let all = self.bounds(tr);
                out.traits.extend(all.traits.iter().filter(|b| self.t.at(b.1, 0) == this));
                out.equal.extend(all.equal.iter().filter(|b| self.t.at(b.1, 0) == this));
            }
        }
        let out = Rc::new(self.elaborate(&out));
        self.item_bounds.insert(id, out.clone());
        out
    }

    // Types.

    /// Whether the qualifiers from a token on have an `extern` that is not for Rust's own rules.
    fn is_c(&self, a: u32, tok: u32) -> bool {
        let t = &self.r.ast(a).tokens;
        let mut k = tok as usize;
        while t.kind[k] == IDENT && [kw::unsafe_, kw::const_, kw::safe_].contains(&t.data[k]) {
            k += 1;
        }
        t.kind[k] == IDENT
            && t.data[k] == kw::extern_
            && !(t.kind[k + 1] == ftl_syntax::lex::TEXT && text_of(&self.r.s.text, t.start[k + 1]).to_ascii_lowercase().starts_with("\"rust"))
    }
    /// Whether a crate is another one, or uses it in some way.
    pub fn reaches(&self, from: usize, to: usize) -> bool {
        self.sees(from as u32, to as u32)
    }
    /// The types of what the body of a function gets: for `mut ap: ...` that is a `VaList`.
    pub fn given(&mut self, d: u32) -> Vec<Ty> {
        let sig = self.sig(d);
        let mut all = sig.params.clone();
        if sig.variadic {
            all.push(self.t.make(Kind::Adt(self.lang.va_list, EMPTY)));
        }
        all
    }
    /// Whether a function is called by the rules of C.
    pub fn follows_c(&self, d: u32) -> bool {
        let def = self.r.defs[d as usize];
        if def.kind != K::Fn {
            return false;
        }
        let k = self.r.extern_blocks.partition_point(|b| b.0 <= d);
        if k > 0 && d < self.r.extern_blocks[k - 1].1 {
            return self.r.extern_blocks[k - 1].2;
        }
        // `extern "C" fn name`
        let ast = self.r.ast(def.ast);
        let t = &ast.tokens;
        let mut k = ast.nodes[def.node as usize].tok as usize;
        if k < 2 {
            return false;
        }
        k -= 2;
        if t.kind[k] == ftl_syntax::lex::TEXT && k > 0 {
            k -= 1;
        }
        t.kind[k] == IDENT && t.data[k] == kw::extern_ && self.is_c(def.ast, k as u32)
    }
    /// The rules that a function names, if they are neither Rust's nor those of C on this system. Those with
    /// `"custom"` are only assembly, which knows by itself what it is given.
    pub fn other_rules(&self, d: u32) -> Option<&str> {
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let (t, k) = (&ast.tokens, ast.nodes[def.node as usize].tok as usize);
        if def.kind != K::Fn || k < 3 || t.kind[k - 2] != ftl_syntax::lex::TEXT {
            return None;
        }
        let abi = text_of(&self.r.s.text, t.start[k - 2]).split('"').nth(1)?;
        let known = ["C", "system", "cdecl", "sysv64", "custom"].contains(&abi.trim_end_matches("-unwind"));
        (!known && !abi.to_ascii_lowercase().starts_with("rust")).then_some(abi)
    }
    /// Whether a panic that would leave a function stops the program, as those with the rules of C
    /// that are not `"C-unwind"`.
    pub fn stops_panics(&self, d: u32) -> bool {
        if !self.follows_c(d) {
            return false;
        }
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let t = &ast.tokens;
        let k = ast.nodes[def.node as usize].tok as usize - 2;
        t.kind[k] != ftl_syntax::lex::TEXT
            || !text_of(&self.r.s.text, t.start[k])
                .split('"')
                .nth(1)
                .is_some_and(|abi| abi.ends_with("-unwind") || abi.to_ascii_lowercase().starts_with("rust"))
    }
    pub fn ty(&mut self, cx: In, a: u32, x: u32) -> Ty {
        let from = self.i.pending.len();
        let t = self.ty_of(cx, a, x);
        self.settle(cx, from);
        t
    }
    /// What an item says is read when it is first needed, which may be within a body: nothing that
    /// was to be found out for it is of use there.
    fn settle(&mut self, cx: In, from: usize) {
        if !cx.body {
            self.i.pending.truncate(from);
        }
    }
    fn ty_of(&mut self, cx: In, a: u32, x: u32) -> Ty {
        if x == 0 {
            return ERROR;
        }
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let k = match n.kind {
            K::Path => return self.path_ty(In { written: true, ..cx }, a, x, 0),
            K::Never => return NEVER,
            K::Infer => return if cx.body { self.var() } else { ERROR },
            K::Paren => return self.ty(cx, a, n.a),
            K::ForAll if ast.nodes[n.b as usize].kind == K::FnPtr => return self.pointer_ty(cx, a, n.b, n.a),
            K::With | K::ForAll => return self.ty(cx, a, n.b),
            K::TupleType => {
                let xs: Vec<Ty> = ast.list(n.a).iter().map(|&y| self.ty(cx, a, y)).collect();
                return self.t.tuple(&xs);
            }
            K::Ref => Kind::Ref(false, self.ty(cx, a, n.a)),
            K::RefMut => Kind::Ref(true, self.ty(cx, a, n.a)),
            K::PtrConst => Kind::Ptr(false, self.ty(cx, a, n.a)),
            K::PtrMut => Kind::Ptr(true, self.ty(cx, a, n.a)),
            K::Slice => Kind::Slice(self.ty(cx, a, n.a)),
            K::Array => Kind::Array(self.ty(cx, a, n.a), self.constant(cx, a, n.b)),
            K::FnPtr => return self.pointer_ty(cx, a, x, 0),
            K::Dyn => return self.dyn_ty(cx, a, ast.list(n.a)),
            K::ImplTrait => {
                if let Some(&t) = self.hidden.get(&(a, x)) {
                    return t;
                }
                let next = self.opaque.len() as u32;
                let k = *self.opaques.entry((a, x)).or_insert(next);
                if k == next {
                    self.opaque.push((a, x, cx.owner));
                }
                let args = self.identity(cx.owner);
                Kind::Opaque(k, args)
            }
            K::MacroCall => {
                let Some(&b) = self.r.s.inside.get(&(a, x)) else { return ERROR };
                return self.ty(cx, b, self.r.ast(b).root);
            }
            K::Builtin => return self.builtin_type(cx, a, n.b),
            // Constants among generic arguments.
            _ => return self.constant(cx, a, x),
        };
        self.t.make(k)
    }
    /// A function pointer in a `for<..>` with the parameters `list`.
    fn pointer_ty(&mut self, cx: In, a: u32, x: u32, list: u32) -> Ty {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let mut xs: Vec<Ty> = vec![];
        for &p in ast.list(n.a) {
            if let Some(p) = self.r.strip(a, p)
                && ast.nodes[p as usize].kind != K::Variadic
            {
                xs.push(self.ty(cx, a, ast.nodes[p as usize].b));
            }
        }
        xs.push(if n.b == 0 { UNIT } else { self.ty(cx, a, n.b) });
        let (c, binds) = (self.is_c(a, n.tok), self.binds_of_pointer(a, x, list));
        let l = self.t.list(&xs);
        self.t.make(Kind::FnPtr(l, c, binds))
    }
    /// `pattern_type!(u32 is 1..)`, whose tokens nothing has read yet.
    fn builtin_type(&mut self, cx: In, a: u32, open: u32) -> Ty {
        let t = &self.r.ast(a).tokens;
        let (mut p, end) = (open as usize + 1, t.data[open as usize] as usize);
        let mut pointer = None;
        if t.kind[p] == b'*' {
            pointer = Some(t.data[p + 1] == kw::mut_);
            p += 2;
        }
        let name = self.r.s.names.get(t.data[p]);
        let mut base = match ftl_resolve::PRIMITIVES.iter().position(|x| *x == name) {
            Some(k) => prim(k as u32),
            None => {
                let g = self.generics(cx.owner);
                let named = |s: &Self, x: Ty| {
                    matches!(s.t.kind(x), Kind::Param(_, id) if id >> 26 == 0 && {
                        let (b, tok) = s.r.locals[id as usize];
                        s.r.ast(b).tokens.data[tok as usize] == t.data[p]
                    })
                };
                g.identity.iter().copied().find(|&x| named(self, x)).unwrap_or(ERROR)
            }
        };
        if let Some(m) = pointer {
            base = self.t.make(Kind::Ptr(m, base));
        }
        let bits = match self.t.kind(base) {
            Kind::Prim(k) => [8, 32, 0, 8, 16, 32, 64, 128, 64, 8, 16, 32, 64, 128, 64, 16, 32, 64, 128][k as usize],
            _ => 64,
        };
        let max = if bits == 128 { u128::MAX } else { (1u128 << bits) - 1 };
        let signed = matches!(self.t.kind(base), Kind::Prim(3..=8));
        // After `is`.
        p += 2;
        let mut range = (1, max);
        if t.kind[p] != b'!' {
            let (low, high) = if signed { (1u128 << (bits - 1), max >> 1) } else { (0, max) };
            let mut parts = vec![];
            while p < end {
                let mut one = (low, high);
                let (mut dots, mut closed) = (false, false);
                while p < end && t.kind[p] != b'|' {
                    match t.kind[p] {
                        NUMBER | IDENT | TEXT | b'-' => {
                            let minus = t.kind[p] == b'-';
                            p += minus as usize;
                            let text = text_of(&self.r.s.text, t.start[p]);
                            let v = match t.kind[p] {
                                NUMBER => crate::check::wide_number(&text.replace('_', "")).unwrap_or(0),
                                TEXT => String::from_utf8(crate::format::unescape(text)).ok().and_then(|s| s.chars().next()).map_or(0, |c| c as u128),
                                _ if text.starts_with("HALF_USIZE") => (max >> 1) - text.ends_with("ONE") as u128,
                                _ => high,
                            };
                            let v = if minus { v.wrapping_neg() & max } else { v };
                            if dots { one.1 = v.wrapping_sub(!closed as u128) & max } else { one = (v, if t.kind[p + 1] == b'.' { high } else { v }) }
                        }
                        b'.' => dots = true,
                        b'=' => closed = true,
                        _ => {}
                    }
                    p += 1;
                }
                parts.push(one);
                p += 1;
            }
            // Two parts, one of which ends with the highest value, go around.
            range = match parts[..] {
                [x] => x,
                [x, y] if x.1 == high => (x.0, y.1),
                [x, y] => (y.0, x.1),
                _ => (0, max),
            };
        }
        let k = self.ranges.iter().position(|r| *r == range).unwrap_or_else(|| {
            self.ranges.push(range);
            self.ranges.len() - 1
        });
        self.t.make(Kind::Pat(base, k as u32))
    }
    fn dyn_ty(&mut self, cx: In, a: u32, bounds: &[u32]) -> Ty {
        // Any type will do for `Self`; it is taken off again.
        let mut b = Bounds::default();
        for &x in bounds {
            self.bound(cx, ERROR, a, x, &mut b);
        }
        // One that is not an auto trait, if there is one.
        let main = b.traits.iter().find(|t| !self.autos[t.0 as usize]);
        let Some(&(d, args)) = main.or(b.traits.iter().min_by_key(|t| t.0)) else { return ERROR };
        let own = self.t.get(args)[1..].to_vec();
        let own = self.t.list(&own);
        let mut pairs: Vec<(u32, Ty)> = b.equal.iter().map(|e| (e.0, e.2)).collect();
        pairs.sort_by_key(|p| p.0);
        // `Send` and the like come first, as pairs with `()`.
        let mut autos: Vec<u32> = b.traits.iter().map(|t| t.0).filter(|&t| t != d && self.autos[t as usize]).collect();
        autos.sort_unstable();
        autos.dedup();
        let autos = autos.into_iter().map(|t| (t, UNIT));
        let mut flat = vec![];
        for (n, t) in autos.chain(pairs) {
            flat.push(self.t.make(Kind::Name(n)));
            flat.push(t);
        }
        let flat = self.t.list(&flat);
        let binds = self.binds_of_dyn(a, bounds);
        self.t.make(Kind::Dyn(d, own, flat, binds))
    }
    /// The type of a path without its last `skip` segments.
    pub fn path_ty(&mut self, cx: In, a: u32, x: u32, skip: usize) -> Ty {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let segs = ast.list(n.a);
        let r = self.r.at(a, x);
        let mut rest = r.rest();
        let last = segs.len() - rest;
        let seg = |k: usize| segs[k];
        let mut t = match r.to() {
            To::Primitive(p) => prim(p),
            To::Param(id) => self.param(id),
            To::SelfType(d) => self.self_ty(d),
            To::Type => self.ty(cx, a, ast.nodes[n.b as usize].a),
            To::Def(d) => {
                let def = self.r.defs[d as usize];
                match def.kind {
                    K::Struct | K::Enum | K::Union => {
                        let args = self.args(cx, d, a, seg(last - 1), &[]);
                        self.t.make(Kind::Adt(d, args))
                    }
                    K::Variant => {
                        // In an expression or pattern.
                        let at = if last >= 2
                            && ast.nodes[seg(last - 1) as usize].a == 0
                            && self.r.defs[def.parent as usize].name == ast.tokens.data[ast.nodes[seg(last - 2) as usize].tok as usize]
                        {
                            last - 2
                        } else {
                            last - 1
                        };
                        let args = self.args(cx, def.parent, a, seg(at), &[]);
                        self.t.make(Kind::Adt(def.parent, args))
                    }
                    K::TypeAlias if self.around(d) != 0 => {
                        // `<T as Trait>::Name`, or `Trait::Name`
                        let (this, tr, at) = if n.b != 0 {
                            let q = ast.nodes[n.b as usize];
                            let p = self.path_of(a, q.b);
                            (self.ty(cx, a, q.a), p, *ast.list(ast.nodes[p as usize].a).last().unwrap())
                        } else {
                            (ERROR, x, seg(last.saturating_sub(2)))
                        };
                        let of = self.around(d);
                        let mut of_args = self.args(cx, of, a, at, &[this]);
                        if let To::Def(t) = self.r.at(a, tr).to()
                            && t != of
                            && self.r.defs[t as usize].kind == K::Trait
                        {
                            of_args = self.args(cx, t, a, at, &[this]);
                        }
                        let all = self.t.get(of_args).to_vec();
                        let args = self.args(cx, d, a, seg(last - 1), &all);
                        self.t.make(Kind::Assoc(d, args))
                    }
                    K::TypeAlias => {
                        let args = self.args(cx, d, a, seg(last - 1), &[]);
                        let t = self.alias(d);
                        self.t.subst(t, args)
                    }
                    K::Trait if n.b == 0 => {
                        // `Trait` for `dyn Trait`, in old code.
                        let mut b = Bounds::default();
                        match self.trait_ref(cx, ERROR, a, x, &mut b) {
                            Some((d, args)) => {
                                let own = self.t.get(args)[1..].to_vec();
                                let own = self.t.list(&own);
                                let binds = self.binds_of_trait(a, x);
                                self.t.make(Kind::Dyn(d, own, EMPTY, binds))
                            }
                            None => ERROR,
                        }
                    }
                    _ => ERROR,
                }
            }
            _ => ERROR,
        };
        while rest > skip {
            let is_self = rest == r.rest()
                && match r.to() {
                    To::SelfType(_) => true,
                    // `<Self>::Name`
                    To::Type => self.is_self_path(a, ast.nodes[n.b as usize].a),
                    _ => false,
                };
            t = self.assoc_ty(cx, t, a, seg(segs.len() - rest), is_self);
            rest -= 1;
        }
        if cx.body { self.normalize(t) } else { t }
    }
    pub fn alias(&mut self, d: u32) -> Ty {
        if let Some(&t) = self.types.get(&d) {
            return t;
        }
        self.types.insert(d, ERROR);
        self.generics(d);
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let x = ast.list(ast.nodes[def.node as usize].a)[3];
        let t = if x == 0 { self.t.make(Kind::Foreign(d)) } else { self.ty(In { owner: d, body: false, written: true }, def.ast, x) };
        self.types.insert(d, t);
        t
    }
    /// What `Self` is in an item.
    pub fn self_ty(&mut self, d: u32) -> Ty {
        match self.r.defs[d as usize].kind {
            K::Impl => self.implementation(d).this,
            K::Trait => self.generics(d).identity[0],
            _ => {
                let args = self.identity(d);
                self.t.make(Kind::Adt(d, args))
            }
        }
    }
    /// `t::Name`, where a bound says which trait has the name.
    fn assoc_ty(&mut self, cx: In, t: Ty, a: u32, seg: u32, is_self: bool) -> Ty {
        let ast = self.r.ast(a);
        let name = ast.tokens.data[ast.nodes[seg as usize].tok as usize];
        let t = self.shallow(t);
        let Some((d, args)) = self.find_assoc(cx.owner, t, name, is_self) else { return ERROR };
        let args = self.t.get(args).to_vec();
        let args = self.args(cx, d, a, seg, &args);
        self.t.make(Kind::Assoc(d, args))
    }
    fn find_assoc(&mut self, owner: u32, t: Ty, name: u32, is_self: bool) -> Option<(u32, List)> {
        let mut at = owner;
        while at != 0 {
            let def = self.r.defs[at as usize];
            if is_self
                && def.kind == K::Impl
                && let Some((d, args)) = self.implementation(at).of
                && let Some(x) = self.assoc_in(d, args, name)
            {
                return Some(x);
            }
            if def.kind == K::Trait && self.generics(at).identity[0] == t {
                let args = self.identity(at);
                if let Some(x) = self.assoc_in(at, args, name) {
                    return Some(x);
                }
            }
            self.generics(at);
            for (w, a, x) in self.written_bounds(at) {
                let Some(tr) = self.bound_trait(a, x) else { continue };
                if !self.has_assoc(tr, name, &mut vec![]) || self.busy.contains(&(a, x)) {
                    continue;
                }
                self.busy.push((a, x));
                let cx = In { owner: at, body: false, written: true };
                let same = match w {
                    Written::Ty(w) => w == t,
                    Written::Node(y) => self.ty(cx, a, y) == t,
                };
                let mut found = None;
                if same {
                    let ast = self.r.ast(a);
                    let mut y = x;
                    while ast.nodes[y as usize].kind == K::ForAll {
                        y = ast.nodes[y as usize].b;
                    }
                    let y = self.path_of(a, ast.nodes[y as usize].a);
                    let seg = *ast.list(ast.nodes[y as usize].a).last().unwrap();
                    let args = if self.is_call_form(a, seg) {
                        self.trait_ref(cx, t, a, y, &mut Bounds::default()).map_or(EMPTY, |r| r.1)
                    } else {
                        self.args(cx, tr, a, seg, &[t])
                    };
                    found = self.assoc_in(tr, args, name);
                }
                self.busy.pop();
                if found.is_some() {
                    return found;
                }
            }
            at = self.around(at);
        }
        // Bounds of `t` itself.
        let k = self.t.kind(t);
        if let Kind::Assoc(_, l) | Kind::Opaque(_, l) = k {
            for &(d, args) in &self.alias_bounds(k).traits {
                let args = self.t.subst_list(args, l);
                if let Some(x) = self.assoc_in(d, args, name) {
                    return Some(x);
                }
            }
        }
        if let Kind::Dyn(d, own, ..) = k {
            let mut args = vec![t];
            args.extend_from_slice(self.t.get(own));
            let args = self.t.list(&args);
            return self.assoc_in(d, args, name);
        }
        None
    }
    /// The arguments of a segment for the item `d`, after those in `first`. In a body missing ones
    /// are inferred, elsewhere they are the defaults.
    pub fn args(&mut self, cx: In, d: u32, a: u32, seg: u32, first: &[Ty]) -> List {
        let g = self.generics(d);
        let ast = self.r.ast(a);
        let mut out = first.to_vec();
        out.truncate(g.parent);
        while out.len() < g.parent {
            let t = if cx.body { self.var() } else { ERROR };
            out.push(t);
        }
        let given: Vec<u32> = if seg == 0 || self.is_call_form(a, seg) {
            vec![]
        } else {
            let all = ast.list(ast.nodes[seg as usize].a);
            all.iter().copied().filter(|&y| !matches!(ast.nodes[y as usize].kind, K::Assoc | K::Lifetime)).collect()
        };
        for (k, p) in g.own.iter().enumerate() {
            let t = match given.get(k) {
                Some(&y) if p.is_const => {
                    let of = match g.identity.get(out.len()).map(|&t| self.t.kind(t)) {
                        Some(Kind::Param(_, id)) => id,
                        _ => u32::MAX,
                    };
                    self.constant_for(cx, a, y, of)
                }
                Some(&y) => self.ty(cx, a, y),
                None if cx.body && (given.is_empty() && !cx.written || p.default == 0) => {
                    if self.r.defs[d as usize].kind == K::Trait && p.default != 0 {
                        self.default(d, p, &out)
                    } else {
                        self.var()
                    }
                }
                None if p.default != 0 => self.default(d, p, &out),
                None => ERROR,
            };
            out.push(t);
        }
        self.t.list(&out)
    }
    pub fn default(&mut self, d: u32, p: &Generic, before: &[Ty]) -> Ty {
        let a = self.r.defs[d as usize].ast;
        let cx = In { owner: d, body: false, written: true };
        let t = if p.is_const { self.constant(cx, a, p.default) } else { self.ty(cx, a, p.default) };
        let l = self.t.list(before);
        self.t.subst(t, l)
    }
    /// A constant as the length of an array or an argument.
    pub fn constant(&mut self, cx: In, a: u32, x: u32) -> Ty {
        self.constant_for(cx, a, x, u32::MAX)
    }
    /// The same for the parameter `of`, whose type it has.
    fn constant_for(&mut self, cx: In, a: u32, x: u32, of: u32) -> Ty {
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Infer if cx.body => return self.var(),
            K::Path => {
                if let To::Param(id) = self.r.at(a, x).to()
                    && self.r.at(a, x).rest() == 0
                {
                    return self.param(id);
                }
            }
            K::Block if ast.list(n.a).len() == 1 => return self.constant_for(cx, a, ast.list(n.a)[0], of),
            K::Paren => return self.constant_for(cx, a, n.a, of),
            _ => {}
        }
        // `value` knows no types, so what may not fit is evaluated with them.
        let wanted = if of == u32::MAX { USIZE } else { self.const_param_ty(of) };
        let most = match self.t.kind(wanted) {
            Kind::Prim(3) => i8::MAX as u64,
            Kind::Prim(4) => i16::MAX as u64,
            Kind::Prim(5) => i32::MAX as u64,
            Kind::Prim(6 | 8) => i64::MAX as u64,
            Kind::Prim(9) => u8::MAX as u64,
            Kind::Prim(10) => u16::MAX as u64,
            Kind::Prim(11) => u32::MAX as u64,
            _ => u64::MAX,
        };
        match self.value(a, x, 0).filter(|&v| v <= most) {
            Some(v) => self.t.make(Kind::Const(v)),
            None => {
                let scope = if cx.body { self.i.scope } else { self.r.defs[cx.owner as usize].within };
                self.anon.push((cx.owner, a, x, scope, of));
                // `impl Iterator<Item = [(); { ..; 4 }]>` is not part of its own length.
                let l = if self.is_closed(a, x, cx.owner) { EMPTY } else { self.identity(cx.owner) };
                self.t.make(Kind::Anon(self.anon.len() as u32 - 1, l))
            }
        }
    }
    /// Whether a block names no parameter of the item that it is in.
    fn is_closed(&self, a: u32, x: u32, owner: u32) -> bool {
        let (n, t) = (self.r.ast(a).nodes[x as usize], &self.r.ast(a).tokens);
        if n.kind != K::Block || t.kind[n.tok as usize] != b'{' {
            return false;
        }
        let mut params = vec![kw::Self_];
        let mut d = owner;
        while d != 0 && !matches!(self.r.defs[d as usize].kind, K::Mod | K::File) {
            let (def, g) = (self.r.defs[d as usize], self.generics_node(d));
            let ast = self.r.ast(def.ast);
            if g != 0 {
                let all = ast.list(ast.nodes[g as usize].a).iter().filter_map(|&p| self.r.strip(def.ast, p));
                params.extend(all.map(|p| ast.tokens.data[ast.nodes[p as usize].tok as usize]));
            }
            d = def.parent;
        }
        // What a macro makes of it is not looked at.
        (n.tok as usize..t.data[n.tok as usize] as usize).all(|k| t.kind[k] != b'!' && (t.kind[k] != IDENT || !params.contains(&t.data[k])))
    }
    /// The value of simple constant expressions.
    pub fn value(&mut self, a: u32, x: u32, depth: u32) -> Option<u64> {
        if depth > 400 || x == 0 {
            return None;
        }
        let ast = self.r.ast(a);
        let n = ast.nodes[x as usize];
        let two = |s: &mut Self, f: fn(u64, u64) -> Option<u64>| f(s.value(a, n.a, depth + 1)?, s.value(a, n.b, depth + 1)?);
        match n.kind {
            K::Literal if ast.tokens.kind[n.tok as usize] == NUMBER => number(text_of(&self.r.s.text, ast.tokens.start[n.tok as usize])),
            K::Literal => match ast.tokens.data[n.tok as usize] {
                _ if ast.tokens.kind[n.tok as usize] != IDENT => {
                    let s = text_of(&self.r.s.text, ast.tokens.start[n.tok as usize]);
                    s.starts_with("b'").then(|| crate::format::unescape(s).first().copied().unwrap_or(0) as u64)
                }
                k => Some((k == kw::true_) as u64),
            },
            K::Path if self.r.at(a, x).rest() == 0 => {
                let To::Def(d) = self.r.at(a, x).to() else { return None };
                let def = self.r.defs[d as usize];
                let b = self.r.ast(def.ast);
                if def.kind != K::Const || self.r.defs[def.parent as usize].kind == K::Trait {
                    return None;
                }
                self.value(def.ast, b.list(b.nodes[def.node as usize].a)[3], depth + 1)
            }
            K::Paren => self.value(a, n.a, depth + 1),
            K::Cast => {
                let v = self.value(a, n.a, depth + 1)?;
                let m = ast.nodes[n.b as usize];
                if m.kind != K::Path || self.r.at(a, n.b).rest() != 0 {
                    return None;
                }
                let To::Primitive(p) = self.r.at(a, n.b).to() else { return None };
                Some(match p {
                    3 => i8::try_from(v).ok()? as u64,
                    4 => i16::try_from(v).ok()? as u64,
                    5 => i32::try_from(v).ok()? as u64,
                    9 => v as u8 as u64,
                    10 => v as u16 as u64,
                    11 => v as u32 as u64,
                    6 | 8 | 12 | 14 => v,
                    _ => return None,
                })
            }
            K::Block if ast.list(n.a).len() == 1 => self.value(a, ast.list(n.a)[0], depth + 1),
            K::Add => two(self, u64::checked_add),
            K::Sub => two(self, u64::checked_sub),
            K::Mul => two(self, u64::checked_mul),
            K::Div => two(self, u64::checked_div),
            K::Shl => two(self, |a, b| a.checked_shl(b as u32).filter(|v| v >> b == a)),
            // Not after a `<<`, which may have lost bits.
            K::Shr if matches!(ast.nodes[n.a as usize].kind, K::Literal | K::Path) => two(self, |a, b| a.checked_shr(b as u32)),
            K::MacroCall => {
                let &b = self.r.s.inside.get(&(a, x))?;
                self.value(b, self.r.ast(b).root, depth + 1)
            }
            _ => None,
        }
    }

    // Functions, fields and impls.

    pub fn sig(&mut self, d: u32) -> Rc<Sig> {
        if let Some(s) = &self.sigs[d as usize] {
            return s.clone();
        }
        let def = self.r.defs[d as usize];
        self.generics(d);
        let cx = In { owner: d, body: false, written: true };
        let ast = self.r.ast(def.ast);
        let mut s = Sig { params: vec![], ret: UNIT, variadic: false };
        if def.kind == K::Fn {
            let l = ast.list(ast.nodes[def.node as usize].a);
            for &p in ast.list(l[2]) {
                let Some(p) = self.r.strip(def.ast, p) else { continue };
                let n = ast.nodes[p as usize];
                if n.kind == K::Variadic || ast.nodes[n.b as usize].kind == K::Variadic {
                    s.variadic = true;
                    continue;
                }
                let mut t = if n.b != 0 { self.ty(cx, def.ast, n.b) } else { ERROR };
                if n.kind == K::SelfParam && n.b == 0 {
                    let around = self.around(d);
                    t = if around == 0 { ERROR } else { self.self_ty(around) };
                    if n.a & 1 != 0 {
                        t = self.t.make(Kind::Ref(n.a & 2 != 0, t));
                    }
                }
                s.params.push(t);
            }
            if l[3] != 0 {
                s.ret = self.ty(cx, def.ast, l[3]);
            }
            if l[5] & qual::ASYNC != 0 {
                s.ret = self.async_body(d, s.ret);
            }
        } else {
            // The constructor of a struct or variant.
            s.params = self.fields(d).iter().map(|f| f.ty).collect();
            let of = if def.kind == K::Variant { def.parent } else { d };
            s.ret = self.self_ty(of);
        }
        let s = Rc::new(s);
        self.sigs[d as usize] = Some(s.clone());
        s
    }
    /// The type of what an `async fn` gives. In a trait it is up to each implementation.
    fn async_body(&mut self, d: u32, ret: Ty) -> Ty {
        let id = self.closures.len() as u32;
        self.closures.push(Closure { owner: d, tree: d, params: EMPTY, ret, pats: vec![], body: 0, is_move: true, edition: 2024, future: Future::Fn });
        let own = self.identity(d);
        let t = self.t.make(Kind::Closure(id, own));
        let of = self.around(d);
        if of == 0 || self.r.defs[of as usize].kind != K::Trait {
            return t;
        }
        let def = self.r.defs[d as usize];
        let n = self.opaque.len() as u32;
        self.opaque.push((def.ast, def.node, d));
        let hidden = self.t.make(Kind::Opaque(n, own));
        let l = self.t.list(&[hidden]);
        let b = Bounds { traits: vec![(self.lang.future_trait, l)], equal: vec![(self.lang.future_output, l, ret)] };
        self.item_bounds.insert(1 << 31 | n, Rc::new(b));
        self.revealed.insert(n, t);
        hidden
    }
    /// What comes out of a future that the language makes.
    pub fn output_of(&mut self, k: Kind) -> Option<Ty> {
        let Kind::Closure(n, l) = k else { return None };
        let c = &self.closures[n as usize];
        let (owner, ret) = (c.owner, c.ret);
        if c.future == Future::No {
            return None;
        }
        Some(if self.identity(owner) == l { ret } else { self.instantiate(ret, l) })
    }
    /// Whether a struct or variant is written with `(..)`, `{..}` or alone.
    pub fn body_kind(&self, d: u32) -> K {
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let n = ast.nodes[def.node as usize];
        let body = if def.kind == K::Variant { n.a } else { ast.list(n.a)[2] };
        ast.nodes[body as usize].kind
    }
    /// Fields of a struct, union or variant, in terms of the type's parameters.
    pub fn fields(&mut self, d: u32) -> Rc<Vec<Field>> {
        if let Some(f) = self.fields.get(&d) {
            return f.clone();
        }
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let n = ast.nodes[def.node as usize];
        let (owner, body) = if def.kind == K::Variant { (def.parent, n.a) } else { (d, ast.list(n.a)[2]) };
        self.generics(owner);
        let mut out = vec![];
        if body != 0 {
            let named = ast.nodes[body as usize].kind == K::Fields;
            for &f in ast.list(ast.nodes[body as usize].a) {
                let Some(f) = self.r.strip(def.ast, f) else { continue };
                let m = ast.nodes[f as usize];
                let ty = self.ty(In { owner, body: false, written: true }, def.ast, m.b);
                let name = if named { ast.tokens.data[m.tok as usize] } else { u32::MAX - out.len() as u32 };
                out.push(Field { vis: m.a, name, ty });
            }
        }
        let out = Rc::new(out);
        self.fields.insert(d, out.clone());
        out
    }
    pub fn implementation(&mut self, d: u32) -> Rc<Impl> {
        if let Some(i) = &self.impls[d as usize] {
            return i.clone();
        }
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let l = ast.list(ast.nodes[def.node as usize].a);
        self.generics(d);
        let cx = In { owner: d, body: false, written: true };
        if self.reading.contains(&d) {
            return Rc::new(Impl { of: None, this: ERROR, negative: false });
        }
        self.reading.push(d);
        let this = self.ty(cx, def.ast, l[2]);
        // `Self` may stand in the trait's arguments.
        self.impls[d as usize] = Some(Rc::new(Impl { of: None, this, negative: false }));
        let of = if l[1] != 0 { self.trait_ref(cx, this, def.ast, l[1], &mut Bounds::default()) } else { None };
        self.reading.pop();
        let i = Rc::new(Impl { of, this, negative: l[4] & qual::NEGATIVE != 0 });
        self.impls[d as usize] = Some(i.clone());
        i
    }
    /// The type of a constant or static.
    pub fn const_ty(&mut self, d: u32) -> Ty {
        if let Some(&t) = self.types.get(&d) {
            return t;
        }
        self.generics(d);
        let def = self.r.defs[d as usize];
        let ast = self.r.ast(def.ast);
        let l = ast.list(ast.nodes[def.node as usize].a);
        let t = self.ty(In { owner: d, body: false, written: true }, def.ast, l[if def.kind == K::Static { 1 } else { 2 }]);
        self.types.insert(d, t);
        t
    }
    /// The type of a constant parameter.
    pub fn const_param_ty(&mut self, id: u32) -> Ty {
        if let Some(&t) = self.const_types.get(&id) {
            return t;
        }
        let (a, tok) = self.r.locals[id as usize];
        let ast = self.r.ast(a);
        let t = match ast.nodes.iter().find(|n| n.kind == K::ConstParam && n.tok == tok) {
            Some(n) => self.ty(In { owner: 0, body: false, written: true }, a, n.a),
            None => USIZE,
        };
        self.const_types.insert(id, t);
        t
    }
    /// The trait's item that an impl's item is for.
    pub fn in_impl(&mut self, i: u32, item: u32) -> Option<u32> {
        let def = self.r.defs[item as usize];
        self.item(i, def.name, def.kind != K::TypeAlias)
    }
}

#[derive(Clone, Copy)]
enum Written {
    Ty(Ty),
    Node(u32),
}

/// The value of an integer literal.
pub fn number(s: &str) -> Option<u64> {
    let s = s.replace('_', "");
    let (radix, digits) = match s.get(..2) {
        Some("0x") => (16, &s[2..]),
        Some("0o") => (8, &s[2..]),
        Some("0b") => (2, &s[2..]),
        _ => (10, &s[..]),
    };
    let end = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    u64::from_str_radix(&digits[..end], radix).ok()
}

impl Cx<'_> {
    /// Gives back the memory of large tables, after the last question.
    pub fn give_back(&mut self) {
        self.t.give_back();
        self.r.give_back();
        (self.chosen, self.projected, self.values, self.settled, self.held) = Default::default();
    }
    /// What takes how much memory, for `FTL_PROGRESS`.
    pub fn weights(&self) -> Vec<(&'static str, usize)> {
        use crate::tree::{Expr, Pat, Tree};
        use ftl_alloc::{of_map, of_vec};
        let all = || self.trees.values().chain(self.anon_trees.values());
        let sum = |f: fn(&Tree) -> usize| all().map(|t| f(t)).sum::<usize>();
        let mut out = self.r.s.weights();
        out.extend(self.r.weights());
        out.extend(self.t.weights());
        out.extend([
            ("typed expressions", sum(|t| t.exprs.len() * size_of::<Expr>())),
            ("room for more of them", sum(|t| (t.exprs.capacity() - t.exprs.len()) * size_of::<Expr>())),
            ("their parts", sum(|t| t.exprs.iter().map(|x| x.e.weight()).sum())),
            ("typed patterns", sum(|t| t.pats.capacity() * size_of::<Pat>())),
            ("the rest of typed bodies", all().count() * size_of::<Tree>() + sum(|t| of_vec(&t.params) + of_vec(&t.locals) + of_vec(&t.at))),
            ("closures", of_vec(&self.closures)),
            (
                "answers about traits",
                of_map(&self.chosen) + of_map(&self.projected) + of_map(&self.values) + self.held.capacity() * 13 + self.settled.capacity() * 5,
            ),
            ("signatures", of_vec(&self.generics) + of_vec(&self.bounds) + of_vec(&self.sigs) + of_vec(&self.impls) + of_map(&self.fields)),
        ]);
        out
    }
}
