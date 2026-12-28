//! How types lie in memory.

use std::rc::Rc;

use ftl_ir::Ty as I;
use ftl_syntax::Kind as K;
use ftl_types::ty::*;

use crate::Low;

/// How a value is held outside of memory.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Abi {
    /// It has no bytes.
    None,
    One(I),
    /// Two values and where the second lies.
    Two(I, I, u32),
    Memory,
}

/// Bytes that never have some values.
#[derive(Clone, Copy, PartialEq, Debug, Eq, Hash)]
pub struct Niche {
    pub at: u64,
    pub size: u32,
    /// The first and last value that is used; the first may be the larger one.
    pub first: u128,
    pub last: u128,
}
impl Niche {
    fn mask(&self) -> u128 {
        if self.size == 16 { u128::MAX } else { (1 << (self.size * 8)) - 1 }
    }
    pub fn free(&self) -> u128 {
        self.first.wrapping_sub(self.last).wrapping_sub(1) & self.mask()
    }
    /// The first of `count` values that are not used, which are taken so that zero becomes one of
    /// them if that is possible, and what is then used in all.
    pub fn take(&self, count: u128) -> (u128, Niche) {
        let mask = self.mask();
        let end = self.last.wrapping_add(count) & mask;
        let before = if self.first > self.last {
            false
        } else if self.first <= mask - self.last {
            count <= self.first
        } else {
            (1..=self.last).contains(&end)
        };
        if before {
            let first = self.first.wrapping_sub(count) & mask;
            (first, Niche { first, ..*self })
        } else {
            (self.last.wrapping_add(1) & mask, Niche { last: end, ..*self })
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Tag {
    /// There is one variant at most, or it is no enum.
    None,
    /// Place, size, and the value for each variant.
    At(u64, u32, Vec<u128>),
    /// Values that the field of this variant never has stand for the others.
    Niche { niche: Niche, data: u32, values: Vec<u128> },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Layout {
    pub size: u64,
    pub align: u32,
    pub abi: Abi,
    /// Of a struct, tuple or closure.
    pub fields: Vec<u64>,
    /// The same for each variant.
    pub variants: Vec<Vec<u64>>,
    pub tag: Tag,
    pub niche: Option<Niche>,
    /// Whether no value can exist.
    pub never: bool,
    pub sized: bool,
}

impl Layout {
    fn plain(size: u64, align: u32, abi: Abi) -> Self {
        Layout { size, align, abi, fields: vec![], variants: vec![], tag: Tag::None, niche: None, never: false, sized: true }
    }
}

/// What `repr` asks for.
#[derive(Clone, Copy, Default)]
pub struct Repr {
    /// The last field has no size for some arguments, and so it stays last for all of them.
    tail: bool,
    pub c: bool,
    pub transparent: bool,
    pub simd: bool,
    pub packed: Option<u32>,
    pub align: u32,
    /// Type of the discriminants.
    pub int: Option<Ty>,
}

fn round(x: u64, a: u32) -> u64 {
    x.next_multiple_of(a.max(1) as u64)
}

impl Low<'_> {
    pub fn repr(&mut self, d: u32) -> Repr {
        if let Some(r) = self.reprs.get(&d) {
            return *r;
        }
        let mut r = Repr::default();
        let def = self.c.r.defs[d as usize];
        let ast = self.c.r.ast(def.ast);
        let t = &ast.tokens;
        let s = self.c.r.s;
        s.attributes(def.krate as usize, ast, def.attrs, |k| {
            if t.kind[k] != ftl_syntax::lex::IDENT || s.names.get(t.data[k]) != "repr" {
                return;
            }
            for p in (k + 2..t.data[k + 1] as usize).filter(|&p| t.kind[p] == ftl_syntax::lex::IDENT) {
                let number = |p: usize| {
                    if t.kind[p + 1] == b'(' { ftl_types::items::number(ftl_expand::rules::text_of(&s.text, t.start[p + 2])).unwrap_or(1) as u32 } else { 1 }
                };
                match s.names.get(t.data[p]) {
                    "C" => r.c = true,
                    "transparent" => r.transparent = true,
                    "simd" => r.simd = true,
                    "packed" => r.packed = Some(number(p)),
                    "align" => r.align = r.align.max(number(p)),
                    n => r.int = ftl_resolve::PRIMITIVES.iter().position(|x| *x == n).map(|k| prim(k as u32)).or(r.int),
                }
            }
        });
        self.reprs.insert(d, r);
        r
    }

    /// The types of the fields of a struct or variant.
    pub fn field_types(&mut self, d: u32, args: List) -> Vec<Ty> {
        let f = self.c.fields(d);
        f.iter().map(|f| self.mono(f.ty, args)).collect()
    }
    /// What decides the metadata of a type without a size: a slice, `str` or `dyn`, or the type itself.
    pub fn tail(&mut self, mut t: Ty) -> Ty {
        loop {
            t = match self.c.t.kind(t) {
                Kind::Adt(d, args) if self.c.r.defs[d as usize].kind == K::Struct => match self.field_types(d, args).last() {
                    Some(&f) => f,
                    None => return t,
                },
                Kind::Tuple(l) if l.1 > 0 => self.c.t.at(l, l.1 as usize - 1),
                Kind::Pat(t, _) => t,
                _ => return t,
            };
        }
    }
    pub fn is_sized(&mut self, t: Ty) -> bool {
        let t = self.tail(t);
        !matches!(self.c.t.kind(t), Kind::Prim(2) | Kind::Slice(_) | Kind::Dyn(..) | Kind::Foreign(_))
    }
    /// The type of what goes with a pointer to `t`.
    pub fn meta(&mut self, t: Ty) -> Option<Ty> {
        if self.is_sized(t) {
            return None;
        }
        let t = self.tail(t);
        match self.c.t.kind(t) {
            Kind::Foreign(_) => None,
            _ => Some(USIZE),
        }
    }

    pub fn layout(&mut self, t: Ty) -> Rc<Layout> {
        if let Some(l) = self.layouts.get(&t) {
            self.futures.uses(t);
            return l.clone();
        }
        // A type that contains itself only behind pointers never gets here twice.
        let before = self.futures.begin();
        let l = self.make_layout(t);
        let l = match self.shapes.get(&l) {
            Some(l) => l.clone(),
            None => {
                let l = Rc::new(l);
                self.shapes.insert(l.clone());
                l
            }
        };
        self.keep_layout(t, &l, before);
        l
    }
    fn make_layout(&mut self, t: Ty) -> Layout {
        let one = |i: I| Layout::plain(i.size() as u64, i.size(), Abi::One(i));
        match self.c.t.kind(t) {
            Kind::Prim(p) => match p {
                0 => Layout { niche: Some(Niche { at: 0, size: 1, first: 0, last: 1 }), ..one(I::I8) },
                1 => Layout { niche: Some(Niche { at: 0, size: 4, first: 0, last: 0x10ffff }), ..one(I::I32) },
                2 => Layout { sized: false, ..Layout::plain(0, 1, Abi::Memory) },
                3 | 9 => one(I::I8),
                4 | 10 | 15 => one(I::I16),
                5 | 11 => one(I::I32),
                7 | 13 => Layout::plain(16, 16, Abi::Two(I::I64, I::I64, 8)),
                16 => one(I::F32),
                17 => one(I::F64),
                18 => Layout::plain(16, 16, Abi::Memory),
                _ => one(I::I64),
            },
            Kind::Never => Layout { never: true, ..Layout::plain(0, 1, Abi::None) },
            Kind::Ref(_, x) | Kind::Ptr(_, x) => {
                let mut l = match self.meta(x) {
                    Some(_) => Layout::plain(16, 8, Abi::Two(I::I64, I::I64, 8)),
                    None => one(I::I64),
                };
                if let Kind::Ref(..) = self.c.t.kind(t) {
                    l.niche = Some(Niche { at: 0, size: 8, first: 1, last: u64::MAX as u128 });
                }
                l
            }
            Kind::FnPtr(..) => Layout { niche: Some(Niche { at: 0, size: 8, first: 1, last: u64::MAX as u128 }), ..one(I::I64) },
            Kind::FnDef(..) => Layout::plain(0, 1, Abi::None),
            Kind::Pat(x, r) => {
                let mut l = (*self.layout(x)).clone();
                let (first, last) = self.c.ranges[r as usize];
                // Of a wide pointer it is about the address.
                let size = if let Abi::Two(I::I64, ..) = l.abi
                    && l.align == 8
                {
                    8
                } else {
                    l.size as u32
                };
                l.niche = Some(Niche { at: 0, size, first, last });
                l
            }
            Kind::Slice(x) => {
                let l = self.layout(x);
                Layout { sized: false, ..Layout::plain(0, l.align, Abi::Memory) }
            }
            Kind::Dyn(..) | Kind::Foreign(_) => Layout { sized: false, ..Layout::plain(0, 1, Abi::Memory) },
            Kind::Array(x, n) => {
                let l = self.layout(x);
                let Kind::Const(n) = self.c.t.kind(n) else {
                    self.problem("the length of an array");
                    return Layout::plain(0, l.align, Abi::Memory);
                };
                let abi = if l.size * n == 0 { Abi::None } else { Abi::Memory };
                Layout { never: l.never && n > 0, ..Layout::plain(l.size * n, l.align, abi) }
            }
            Kind::Tuple(l) => {
                let f = self.c.t.get(l).to_vec();
                self.group(&f, Repr { tail: true, ..Repr::default() }, 0, 1)
            }
            Kind::Closure(..) if self.future_of(t).is_some() => self.future_layout(t),
            Kind::Closure(..) => {
                let f: Vec<Ty> = self.captures(t).iter().map(|c| c.ty).collect();
                self.group(&f, Repr::default(), 0, 1)
            }
            Kind::Adt(d, args) => {
                let r = self.repr(d);
                match self.c.r.defs[d as usize].kind {
                    K::Struct => {
                        let f = self.field_types(d, args);
                        // It matters only where fields may change places.
                        let tail = f.len() > 1 && !r.c && self.c.may_be_open(d);
                        let mut l = self.group(&f, Repr { tail, ..r }, 0, 1);
                        if r.simd {
                            l.align = l.size.next_power_of_two() as u32;
                            l.size = round(l.size, l.align);
                            l.abi = if l.size == 0 { Abi::None } else { Abi::Memory };
                        }
                        if d == self.c.lang.unsafe_cell || d == self.c.lang.unsafe_pinned {
                            l.niche = None;
                        }
                        l
                    }
                    K::Union => {
                        let mut out = Layout::plain(0, r.align.max(1), Abi::Memory);
                        let fields = self.field_types(d, args);
                        let mut abis = vec![];
                        for f in &fields {
                            let l = self.layout(*f);
                            out.size = out.size.max(l.size);
                            out.align = out.align.max(r.packed.map_or(l.align, |p| l.align.min(p)));
                            if l.size > 0 {
                                abis.push(l.abi);
                            }
                        }
                        out.fields = vec![0; fields.len()];
                        out.size = round(out.size, out.align);
                        out.abi = match abis[..] {
                            [] => Abi::None,
                            [x, ..] if abis.iter().all(|y| *y == x) => x,
                            _ => Abi::Memory,
                        };
                        out
                    }
                    _ => self.enum_layout(d, args, r),
                }
            }
            _ => {
                let text = self.c.show(t);
                self.problem(&format!("the layout of {text}"));
                Layout::plain(0, 1, Abi::None)
            }
        }
    }
    /// Fields one after another from `start`, in the order that rustc gives them.
    pub(crate) fn group(&mut self, fields: &[Ty], r: Repr, start: u64, align: u32) -> Layout {
        let all: Vec<Rc<Layout>> = fields.iter().map(|&f| self.layout(f)).collect();
        let out = group(&all, r, start, align, false);
        // Values that a type never has are best at one of its ends, where they leave the most room
        // for the other variants of an enum.
        if let Some(n) = out.niche
            && !r.tail
            && out.sized
            && fields.len() > 1
            && n.at != 0
            && out.size > n.at + n.size as u64
        {
            let other = group(&all, r, start, align, true);
            let at = other.niche.unwrap().at;
            if at > n.at && at > out.size - n.at - n.size as u64 {
                return other;
            }
        }
        out
    }
    fn enum_layout(&mut self, d: u32, args: List, r: Repr) -> Layout {
        let variants = self.variants(d);
        let fields: Vec<Vec<Ty>> = variants.iter().map(|&v| self.field_types(v, args)).collect();
        let plain = Repr::default();
        let alone: Vec<Layout> = fields.iter().map(|f| self.group(f, plain, 0, 1)).collect();
        let fixed = r.c || r.int.is_some();
        // Variants that cannot exist need no place.
        let absent = |l: &Layout| !fixed && l.never && l.size == 0;
        let present: Vec<usize> = (0..alone.len()).filter(|&k| !absent(&alone[k])).collect();
        let shape = |l: &Layout| l.fields.clone();
        if !fixed && present.len() <= 1 {
            let mut out = match present.first() {
                Some(&k) => alone[k].clone(),
                None => Layout { never: true, ..Layout::plain(0, 1, Abi::None) },
            };
            out.variants = alone.iter().map(shape).collect();
            out.fields = vec![];
            return out;
        }
        let never = alone.iter().all(|l| l.never);
        let filled = if fixed { None } else { self.filled(r, &fields, &alone, &present) };
        // Where the values fill all space, a tag needs more.
        if let Some((l, true)) = filled {
            return l;
        }
        let tagged = self.tagged(d, r, &fields, &alone, never);
        let free = |l: &Layout| l.niche.map_or(0, |n| n.free());
        match filled {
            Some((l, _)) if (l.size, std::cmp::Reverse(free(&l))) < (tagged.size, std::cmp::Reverse(free(&tagged))) => l,
            _ => tagged,
        }
    }
    /// The layout of an enum whose largest variant has values that stand for all others, and whether
    /// one with a tag is larger for sure.
    fn filled(&mut self, r: Repr, fields: &[Vec<Ty>], alone: &[Layout], present: &[usize]) -> Option<(Layout, bool)> {
        let data = (0..alone.len()).max_by_key(|&k| alone[k].size)?;
        let n = alone[data].niche?;
        let others: Vec<usize> = present.iter().copied().filter(|&k| k != data).collect();
        let first = *others.first()?;
        let count = (others[others.len() - 1] - first + 1) as u128;
        if n.free() < count {
            return None;
        }
        let align = alone.iter().map(|l| l.align).max()?.max(r.align);
        let size = round(alone[data].size, align);
        let after = n.at + n.size as u64;
        let mut variants = vec![];
        for (k, l) in alone.iter().enumerate() {
            let by = if k == data || l.size <= n.at { 0 } else { round(after, l.align) };
            if by + l.size > size {
                return None;
            }
            variants.push(l.fields.iter().map(|f| f + by).collect());
        }
        let (from, rest) = n.take(count);
        let values = (0..alone.len()).map(|k| if others.contains(&k) { from.wrapping_add((k - first) as u128) & n.mask() } else { 0 }).collect();
        let small = (0..alone.len()).all(|k| k == data || alone[k].size == 0);
        let same = size == alone[data].size && alone.iter().all(|l| l.align <= alone[data].align);
        let mut out = alone[data].clone();
        out.align = align;
        out.size = size;
        out.variants = variants;
        out.fields = vec![];
        out.tag = Tag::Niche { niche: n, data: data as u32, values };
        out.niche = (rest.free() > 0).then_some(rest);
        out.never = false;
        if !small || !same {
            out.abi = Abi::Memory;
        }
        let used: u64 = fields[data].iter().map(|&f| self.layout(f).size).sum();
        Some((out, used == size))
    }
    /// The layout of an enum with a tag.
    fn tagged(&mut self, d: u32, r: Repr, fields: &[Vec<Ty>], alone: &[Layout], never: bool) -> Layout {
        let plain = Repr::default();
        let fixed = r.c || r.int.is_some();
        let given = self.discriminants(d);
        let int = r.int.unwrap_or(ISIZE);
        let signed = matches!(self.c.t.kind(int), Kind::Prim(3..=8));
        let mut size = match r.int {
            Some(t) => self.layout(t).size as u32,
            None if r.c => 4,
            None => 1,
        };
        if !fixed {
            let fits = |size: u32, v: u128| {
                let bits = size * 8;
                if signed {
                    (v as i128) >= -(1i128 << (bits - 1)) && (v as i128) < 1i128 << (bits - 1) || v < 1 << bits && !given.iter().any(|v| (*v as i128) < 0)
                } else {
                    v < 1 << bits
                }
            };
            while size < 8 && !given.iter().all(|&v| fits(size, v)) {
                size *= 2;
            }
        }
        let mut out = Layout::plain(size as u64, size, Abi::Memory);
        let widest = alone.iter().map(|l| l.align).max().unwrap_or(1);
        // In C the union of all variants comes after the tag.
        let start = if r.c { round(size as u64, widest) } else { size as u64 };
        let mut inner = vec![];
        for f in fields {
            let l = self.group(f, Repr { c: fixed, ..plain }, start, size);
            out.size = out.size.max(l.size);
            out.align = out.align.max(l.align);
            out.variants.push(l.fields.clone());
            inner.push(l);
        }
        out.align = out.align.max(r.align);
        out.size = round(out.size, out.align);
        if !fixed {
            // The tag takes the space before the first field.
            let mut space = 256;
            for (f, l) in fields.iter().zip(&inner) {
                let all: Vec<_> = f.iter().map(|&t| self.layout(t)).collect();
                let first = (0..f.len()).filter(|&k| all[k].size > 0 || all[k].align > 1).min_by_key(|&k| l.fields[k]);
                space = first.map_or(space, |k| space.min(all[k].align));
            }
            if space <= 8 {
                size = size.max(space);
            }
        }
        let mask = if size == 16 { u128::MAX } else { (1u128 << (size * 8)) - 1 };
        let values: Vec<u128> = given.iter().map(|v| v & mask).collect();
        // Variants that cannot exist leave their value to others.
        let mut sorted: Vec<u128> = values.iter().zip(alone).filter(|x| r.c || !x.1.never).map(|x| *x.0).collect();
        sorted.sort_unstable();
        if sorted.is_empty() {
            sorted.push(0);
        }
        // The largest gap between values is free.
        let mut niche = Niche { at: 0, size, first: sorted[0], last: sorted[sorted.len() - 1] };
        for w in sorted.windows(2) {
            let n = Niche { first: w[1], last: w[0], ..niche };
            if n.free() > niche.free() {
                niche = n;
            }
        }
        out.niche = Some(niche);
        out.never = never;
        out.tag = Tag::At(0, size, values);
        let tag = [I::I8, I::I16, I::I32, I::I32, I::I64][size.trailing_zeros().min(3) as usize + (size == 8) as usize];
        // A tag alone, or a tag and one value at the same place in all variants that have any.
        let mut parts: Vec<(u64, I)> = vec![];
        for (f, l) in fields.iter().zip(&inner) {
            for (k, &t) in f.iter().enumerate() {
                match self.layout(t).abi {
                    Abi::None => {}
                    Abi::One(i) => parts.push((l.fields[k], i)),
                    _ => return out,
                }
            }
        }
        parts.sort_by_key(|p| (p.0, p.1 as u8));
        parts.dedup();
        out.abi = match parts[..] {
            _ if size > 8 => Abi::Memory,
            [] if out.size == size as u64 => Abi::One(tag),
            [(at, i)] if out.size == round(at + i.bits() as u64 / 8, out.align) && fields.iter().all(|f| f.len() <= 1) => Abi::Two(tag, i, at as u32),
            _ => Abi::Memory,
        };
        out
    }
    pub fn variants(&self, d: u32) -> Vec<u32> {
        self.c.items(d).filter(|&v| self.c.r.defs[v as usize].kind == K::Variant).collect()
    }
    /// The discriminant of one variant. The others may depend on it, and may not be known yet.
    pub fn discriminant_of(&mut self, v: u32) -> u128 {
        let all = self.variants(self.c.r.defs[v as usize].parent);
        let mut k = all.iter().position(|&x| x == v).unwrap_or(0);
        let mut more = 0;
        loop {
            let def = self.c.r.defs[all[k] as usize];
            let given = self.c.r.ast(def.ast).nodes[def.node as usize].b;
            if given != 0 {
                let own = self.c.value(def.ast, given, 0).map(|v| v as u128);
                return own.or_else(|| self.known_value(crate::Item::Const(all[k], EMPTY))).unwrap_or(0).wrapping_add(more);
            }
            if k == 0 {
                return more;
            }
            k -= 1;
            more += 1;
        }
    }
    /// The discriminants of an enum's variants.
    pub fn discriminants(&mut self, d: u32) -> Vec<u128> {
        if let Some(v) = self.discriminants.get(&d) {
            return v.clone();
        }
        let mut next = 0u128;
        let mut out = vec![];
        for v in self.variants(d) {
            let def = self.c.r.defs[v as usize];
            let given = self.c.r.ast(def.ast).nodes[def.node as usize].b;
            if given != 0 {
                next = match self.c.value(def.ast, given, 0) {
                    Some(v) => v as u128,
                    None => self.known_value(crate::Item::Const(v, EMPTY)).unwrap_or(next),
                };
            }
            out.push(next);
            next = next.wrapping_add(1);
        }
        self.discriminants.insert(d, out.clone());
        out
    }
}

/// The same with the largest niche near the start, or near the end.
fn group(all: &[Rc<Layout>], r: Repr, start: u64, align: u32, at_end: bool) -> Layout {
    let mut order: Vec<usize> = (0..all.len()).collect();
    let pack = |a: u32| r.packed.map_or(a, |p| a.min(p));
    if !r.c && !r.simd && all.len() > 1 {
        // The last one stays there if it has no size for some types.
        let n = all.len() - (r.tail || !all[all.len() - 1].sized) as usize;
        let free = |k: usize| all[k].niche.map_or(0, |n| n.free());
        let widest = all[..n].iter().map(|l| l.align).max().unwrap_or(1);
        let most = (0..n).map(free).max().unwrap_or(0);
        let wants = |k: usize| {
            let l = &all[k];
            if r.packed.is_some() {
                return pack(l.align);
            }
            let size = (l.align as u64).max(l.size).trailing_zeros();
            match at_end {
                _ if most == 0 => size,
                false => size.min(widest.trailing_zeros()),
                true if free(k) == most => l.align.trailing_zeros(),
                true => size,
            }
        };
        if start > 0 {
            // After a tag the small ones come first.
            order[..n].sort_by_key(|&k| (wants(k), free(k)));
        } else {
            order[..n].sort_by_key(|&k| {
                let niche = all[k].niche;
                let first = niche.map_or(0, |n| if at_end { !(all[k].size - n.size as u64 - n.at) } else { n.at });
                (std::cmp::Reverse(wants(k)), if at_end { free(k) } else { !free(k) }, first)
            });
        }
    }
    let mut out = Layout::plain(start, align.max(r.align).max(1), Abi::Memory);
    out.fields = vec![0; all.len()];
    let mut parts = vec![];
    for k in order {
        let l = &all[k];
        out.align = out.align.max(pack(l.align));
        out.size = round(out.size, pack(l.align));
        out.fields[k] = out.size;
        if l.size > 0 || !l.sized {
            parts.push((out.size, l.clone()));
        }
        if let Some(n) = l.niche {
            let n = Niche { at: n.at + out.size, ..n };
            if out.niche.is_none_or(|o| o.free() < n.free() || at_end && o.free() == n.free()) {
                out.niche = Some(n);
            }
        }
        out.size += l.size;
        out.sized &= l.sized;
        out.never |= l.never;
    }
    out.size = round(out.size, out.align);
    out.abi = match &parts[..] {
        [] if start == 0 => Abi::None,
        [(0, l)] if start == 0 && l.sized && l.size == out.size => l.abi,
        [(0, a), (at, b)] if start == 0 && b.sized => match (a.abi, b.abi) {
            (Abi::One(x), Abi::One(y)) => Abi::Two(x, y, *at as u32),
            _ => Abi::Memory,
        },
        _ => Abi::Memory,
    };
    out
}
