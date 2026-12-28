//! Types, each of which exists once: equal types have equal numbers.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;

use ftl_resolve::Fx;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct Ty(pub u32);

/// A list of types: where it is in the pool, and its length.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct List(pub u32, pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Error,
    Never,
    /// Index into `PRIMITIVES`.
    Prim(u8),
    /// Struct, enum or union.
    Adt(u32, List),
    /// Whether it is `mut`.
    Ref(bool, Ty),
    Ptr(bool, Ty),
    Slice(Ty),
    Array(Ty, Ty),
    Tuple(List),
    /// The type of a function or constructor by itself.
    FnDef(u32, List),
    /// Parameters, and at last the result; whether it follows the rules of C.
    FnPtr(List, bool, Binds),
    /// Its number, and the arguments of the item that it is in.
    Closure(u32, List),
    /// Trait, its arguments without `Self`, and pairs of `Name` and type: first other traits such as
    /// `Send`, with `()`, and then what associated types are.
    Dyn(u32, List, List, Binds),
    /// Place among the arguments of its item, and its number.
    Param(u32, u32),
    /// `<T as Trait<..>>::Name`, which nothing more is known about: the arguments of the trait and its own.
    Assoc(u32, List),
    /// `impl Trait` as a result, by number, with the arguments of its function.
    Opaque(u32, List),
    Foreign(u32),
    /// A type of which only some values are allowed: index into `Cx::ranges`.
    Pat(Ty, u32),
    Var(u32),
    /// Values of constants, which stand among types as arguments.
    Const(u64),
    /// One of 128 bits that needs them: the lower and the upper half.
    Wide(u64, u64),
    /// A constant that is not evaluated; it equals any other.
    Unknown,
    Name(u32),
    /// A constant that has to be calculated: index into `Cx::anon`, and the arguments of the item
    /// that it is in. As far as inference is concerned, it equals any other.
    Anon(u32, List),
}

/// Which lifetimes a function pointer or trait object binds: 0, or the number of a text in `Cx`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Binds([u8; 3]);

impl Binds {
    pub fn new(n: u32) -> Self {
        let [a, b, c, high] = n.to_le_bytes();
        // With more than that, some are not told apart.
        if high == 0 { Binds([a, b, c]) } else { Binds::default() }
    }
    pub fn number(self) -> u32 {
        let [a, b, c] = self.0;
        u32::from_le_bytes([a, b, c, 0])
    }
}
const _: () = assert!(size_of::<Kind>() == 24);

pub const INFER: u8 = 1;
pub const PARAM: u8 = 2;
pub const ALIAS: u8 = 4;
/// It has an `impl Trait` whose type is known only from a body.
pub const HIDDEN: u8 = 8;
/// It has a closure.
pub const CLOSURE: u8 = 16;

pub(crate) type Map<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

pub struct Types {
    pub kinds: Vec<Kind>,
    flags: Vec<u8>,
    /// All types by hash: a table with a power of two of places, at most three quarters of them
    /// taken, by a part of the hash and the type. `Ty(u32::MAX)` is a free place.
    known: Vec<(u32, Ty)>,
    pool: Vec<Ty>,
    /// The same for lists; a free place has an empty one.
    lists: Vec<(u32, List)>,
    taken: usize,
}

/// Types with fixed numbers.
pub const ERROR: Ty = Ty(0);
pub const NEVER: Ty = Ty(1);
pub const UNIT: Ty = Ty(2);
pub const UNKNOWN: Ty = Ty(3);
/// The built-in types follow in the order of `PRIMITIVES`.
const PRIM: u32 = 4;
pub const fn prim(k: u32) -> Ty {
    Ty(PRIM + k)
}
pub const BOOL: Ty = prim(0);
pub const CHAR: Ty = prim(1);
pub const STR: Ty = prim(2);
pub const ISIZE: Ty = prim(8);
pub const I32: Ty = prim(5);
pub const U8: Ty = prim(9);
pub const U32: Ty = prim(11);
pub const USIZE: Ty = prim(14);
pub const F64: Ty = prim(17);
impl Default for Ty {
    fn default() -> Self {
        ERROR
    }
}
pub const EMPTY: List = List(0, 0);

pub fn is_int(p: u8) -> bool {
    (3..=14).contains(&p)
}
pub fn is_float(p: u8) -> bool {
    (15..=18).contains(&p)
}

impl Default for Types {
    fn default() -> Self {
        let mut t = Types { kinds: vec![], flags: vec![], known: vec![], pool: vec![], lists: vec![], taken: 0 };
        t.make(Kind::Error);
        t.make(Kind::Never);
        t.make(Kind::Tuple(EMPTY));
        t.make(Kind::Unknown);
        for k in 0..19 {
            t.make(Kind::Prim(k));
        }
        t
    }
}

impl Types {
    pub fn kind(&self, t: Ty) -> Kind {
        self.kinds[t.0 as usize]
    }
    pub fn has(&self, t: Ty, flags: u8) -> bool {
        self.flags[t.0 as usize] & flags != 0
    }
    pub fn any(&self, l: List, flags: u8) -> bool {
        self.get(l).iter().any(|&t| self.has(t, flags))
    }
    pub fn get(&self, l: List) -> &[Ty] {
        &self.pool[l.0 as usize..][..l.1 as usize]
    }
    pub fn at(&self, l: List, k: usize) -> Ty {
        self.pool[l.0 as usize + k]
    }
    pub fn list(&mut self, xs: &[Ty]) -> List {
        if xs.is_empty() {
            return EMPTY;
        }
        let mut h = xs.len() as u64;
        for x in xs {
            h = (h.rotate_left(5) ^ x.0 as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        if self.taken * 4 >= self.lists.len() * 3 {
            self.room_for_lists(self.taken + 1);
        }
        let mask = self.lists.len() - 1;
        // The high bits of a product are the good ones.
        let h = (h >> 32) as u32;
        let mut k = h as usize & mask;
        loop {
            let (g, l) = self.lists[k];
            if l.1 == 0 {
                break;
            }
            if g == h && self.pool[l.0 as usize..][..l.1 as usize] == *xs {
                return l;
            }
            k = (k + 1) & mask;
        }
        let l = List(self.pool.len() as u32, xs.len() as u32);
        self.pool.extend_from_slice(xs);
        self.lists[k] = (h, l);
        self.taken += 1;
        l
    }
    fn room_for_lists(&mut self, n: usize) {
        let size = (n * 4 / 3 + 1).next_power_of_two().max(1 << 12);
        if size <= self.lists.len() {
            return;
        }
        let old = std::mem::replace(&mut self.lists, vec![(0, EMPTY); size]);
        for x in old.into_iter().filter(|x| x.1.1 != 0) {
            let mut k = x.0 as usize & (size - 1);
            while self.lists[k].1.1 != 0 {
                k = (k + 1) & (size - 1);
            }
            self.lists[k] = x;
        }
    }
    fn room_for_types(&mut self, n: usize) {
        let size = (n * 4 / 3 + 1).next_power_of_two().max(1 << 12);
        if size <= self.known.len() {
            return;
        }
        let free = (0, Ty(u32::MAX));
        for x in std::mem::replace(&mut self.known, vec![free; size]).into_iter().filter(|x| x.1.0 != u32::MAX) {
            let mut k = x.0 as usize & (size - 1);
            while self.known[k].1.0 != u32::MAX {
                k = (k + 1) & (size - 1);
            }
            self.known[k] = x;
        }
    }
    /// Makes room for more: one `part`th of what there is.
    pub fn reserve(&mut self, part: usize) {
        self.kinds.reserve(self.kinds.len() / part);
        self.flags.reserve(self.flags.len() / part);
        self.room_for_types(self.kinds.len() + self.kinds.len() / part);
        self.pool.reserve(self.pool.len() / part);
        self.room_for_lists(self.taken + self.taken / part);
    }
    /// The value of a constant of type `of` as an argument.
    pub fn number(&mut self, v: u128, of: Ty) -> Ty {
        // `i128` and `u128`
        let wide = matches!(self.kind(of), Kind::Prim(7 | 13)) && v >> 64 != 0;
        self.make(if wide { Kind::Wide(v as u64, (v >> 64) as u64) } else { Kind::Const(v as u64) })
    }
    pub fn make(&mut self, k: Kind) -> Ty {
        if self.kinds.len() * 4 >= self.known.len() * 3 {
            self.room_for_types(self.kinds.len() + 1);
        }
        let h = (std::hash::BuildHasher::hash_one(&BuildHasherDefault::<Fx>::default(), k)) as u32;
        let mask = self.known.len() - 1;
        let mut place = h as usize & mask;
        loop {
            let (g, t) = self.known[place];
            if t.0 == u32::MAX {
                break;
            }
            if g == h && self.kinds[t.0 as usize] == k {
                return t;
            }
            place = (place + 1) & mask;
        }
        let all = |s: &Self, l: List| s.get(l).iter().fold(0, |f, t| f | s.flags[t.0 as usize]);
        let of = |s: &Self, t: Ty| s.flags[t.0 as usize];
        let flags = match k {
            Kind::Var(_) => INFER,
            Kind::Param(..) => PARAM,
            Kind::Ref(_, t) | Kind::Ptr(_, t) | Kind::Slice(t) | Kind::Pat(t, _) => of(self, t),
            Kind::Array(t, n) => of(self, t) | of(self, n),
            Kind::Adt(_, l) | Kind::Tuple(l) | Kind::FnDef(_, l) | Kind::FnPtr(l, ..) => all(self, l),
            Kind::Closure(_, l) => all(self, l) | CLOSURE,
            Kind::Assoc(_, l) => all(self, l) | ALIAS,
            Kind::Opaque(_, l) => all(self, l) | HIDDEN,
            // `normalize` puts its value there.
            Kind::Anon(_, l) => all(self, l) | ALIAS | HIDDEN,
            Kind::Dyn(_, l, m, _) => all(self, l) | all(self, m),
            _ => 0,
        };
        let t = Ty(self.kinds.len() as u32);
        self.kinds.push(k);
        self.flags.push(flags);
        self.known[place] = (h, t);
        t
    }
    pub fn tuple(&mut self, xs: &[Ty]) -> Ty {
        let l = self.list(xs);
        self.make(Kind::Tuple(l))
    }
    /// The same type with its parts replaced by `f`.
    pub fn map_parts(&mut self, t: Ty, f: &mut dyn FnMut(&mut Self, Ty) -> Ty) -> Ty {
        let old = self.kind(t);
        let k = match old {
            Kind::Ref(m, x) => Kind::Ref(m, f(self, x)),
            Kind::Ptr(m, x) => Kind::Ptr(m, f(self, x)),
            Kind::Slice(x) => Kind::Slice(f(self, x)),
            Kind::Pat(x, r) => Kind::Pat(f(self, x), r),
            Kind::Array(x, n) => Kind::Array(f(self, x), f(self, n)),
            Kind::Adt(d, l) => Kind::Adt(d, self.map_list(l, f)),
            Kind::Tuple(l) => Kind::Tuple(self.map_list(l, f)),
            Kind::FnDef(d, l) => Kind::FnDef(d, self.map_list(l, f)),
            Kind::Closure(d, l) => Kind::Closure(d, self.map_list(l, f)),
            Kind::Anon(d, l) => Kind::Anon(d, self.map_list(l, f)),
            Kind::FnPtr(l, c, b) => Kind::FnPtr(self.map_list(l, f), c, b),
            Kind::Opaque(d, l) => Kind::Opaque(d, self.map_list(l, f)),
            Kind::Assoc(d, l) => Kind::Assoc(d, self.map_list(l, f)),
            Kind::Dyn(d, l, m, b) => Kind::Dyn(d, self.map_list(l, f), self.map_list(m, f), b),
            _ => return t,
        };
        if k == old { t } else { self.make(k) }
    }
    pub fn map_list(&mut self, l: List, f: &mut dyn FnMut(&mut Self, Ty) -> Ty) -> List {
        let mut buf = [ERROR; 8];
        let n = l.1 as usize;
        if n <= 8 {
            for (k, b) in buf[..n].iter_mut().enumerate() {
                let t = self.at(l, k);
                *b = f(self, t);
            }
            return if buf[..n] == *self.get(l) { l } else { self.list(&buf[..n]) };
        }
        let old = self.get(l).to_vec();
        let new: Vec<Ty> = old.iter().map(|&t| f(self, t)).collect();
        self.list(&new)
    }
    /// Replaces parameters by the arguments at their place.
    pub fn subst(&mut self, t: Ty, args: List) -> Ty {
        if !self.has(t, PARAM) {
            return t;
        }
        if let Kind::Param(k, _) = self.kind(t) {
            return if k < args.1 { self.at(args, k as usize) } else { ERROR };
        }
        self.map_parts(t, &mut |s, x| s.subst(x, args))
    }
    pub fn subst_list(&mut self, l: List, args: List) -> List {
        self.map_list(l, &mut |s, x| s.subst(x, args))
    }
}

impl Types {
    pub(crate) fn give_back(&mut self) {
        (self.kinds, self.flags, self.known, self.pool, self.lists) = Default::default();
    }
    /// What takes how much memory, for `FTL_PROGRESS`.
    pub fn weights(&self) -> Vec<(&'static str, usize)> {
        use ftl_alloc::of_vec;
        vec![("types", of_vec(&self.kinds) + of_vec(&self.flags) + of_vec(&self.known)), ("lists of types", of_vec(&self.pool) + of_vec(&self.lists))]
    }
}

impl Types {
    pub fn counts(&self) {
        let infer = self.flags.iter().filter(|&&f| f & INFER != 0).count();
        let param = self.flags.iter().filter(|&&f| f & (INFER | PARAM) == PARAM).count();
        let alias = self.flags.iter().filter(|&&f| f & (INFER | PARAM) == 0 && f & (ALIAS | HIDDEN) != 0).count();
        eprintln!(
            "types: {} of {}, {} bytes each; {infer} with variables, {param} with parameters, {alias} with aliases; map {} of {}",
            self.kinds.len(),
            self.kinds.capacity(),
            size_of::<Kind>(),
            self.kinds.len(),
            self.known.len()
        );
        let mut kinds = std::collections::BTreeMap::new();
        for k in &self.kinds {
            let s = format!("{k:?}");
            *kinds.entry(s[..s.find('(').unwrap_or(s.len())].to_string()).or_insert(0) += 1;
        }
        eprintln!("{kinds:?}");
        eprintln!("lists: {} of {}, all of them {} of {}", self.taken, self.lists.len(), self.pool.len(), self.pool.capacity());
    }
}
