//! `#[derive]` for the traits that the compiler implements, written the way rustc does.
//!
//! The result is text in which `__core` is the crate `core` and `__s0`, `__s1`.. stand for tokens
//! of the item.

use std::fmt::Write;
use std::ops::Range;

use ftl_syntax::lex::{IDENT, LIFETIME, kw};
use ftl_syntax::{Ast, Fragment, Fragments, Kind, Names};

pub const TRAITS: [&str; 10] = ["Clone", "Copy", "Debug", "Default", "PartialEq", "Eq", "PartialOrd", "Ord", "Hash", "ConstParamTy"];

pub struct Item<'a> {
    pub ast: &'a Ast,
    pub names: &'a Names,
    pub node: u32,
    /// Which of `TRAITS` it derives, as bits.
    pub traits: u32,
    pub packed: bool,
    /// Whether `cfg` removed what starts at a token.
    pub dead: &'a dyn Fn(u32) -> bool,
    /// Whether a variant has `#[default]`.
    pub default: &'a dyn Fn(u32) -> bool,
}

struct Variant {
    /// As written in the item, without a prefix.
    name: String,
    /// How it looks in the output.
    shown: String,
    fields: Vec<Field>,
    named: bool,
    /// Without fields, though it has brackets: `cfg` may have removed them.
    empty: bool,
    default: bool,
}
struct Field {
    /// A name or number.
    name: String,
    shown: String,
    ty: String,
    /// The type's tokens.
    range: Range<usize>,
}
struct Param {
    name: String,
    /// `T`, `'a` or `const N`
    head: String,
    bounds: Option<String>,
    is_type: bool,
    id: u32,
}

struct Writer<'a> {
    item: &'a Item<'a>,
    out: String,
    splices: Vec<Range<usize>>,
    name: String,
    is_enum: bool,
    variants: Vec<Variant>,
    params: Vec<Param>,
    wheres: Option<String>,
}

const CMP: &str = "__core::cmp::Ordering";
const DISCR: &str = "__core::intrinsics::discriminant_value";

/// The impls as text, and the tokens to put into them. `None` if the item is malformed.
pub fn derive(item: &Item) -> Option<(String, Vec<Range<usize>>)> {
    let ast = item.ast;
    let n = ast.nodes[item.node as usize];
    let mut w = Writer {
        item,
        out: String::new(),
        splices: vec![],
        name: String::new(),
        is_enum: n.kind == Kind::Enum,
        variants: vec![],
        params: vec![],
        wheres: None,
    };
    w.name = w.token(n.tok);
    let after = w.generics(n.tok as usize + 1)?;
    w.where_clause(after);
    let last = ast.list(n.a)[2];
    if w.is_enum {
        for &v in ast.list(last) {
            let Some((v, default)) = w.live(v, item.default) else { continue };
            let x = ast.nodes[v as usize];
            let v = w.variant(x.tok, x.a, default)?;
            w.variants.push(v);
        }
    } else {
        let v = w.variant(n.tok, last, false)?;
        w.variants.push(v);
    }
    for (k, t) in TRAITS.iter().enumerate() {
        if item.traits & 1 << k != 0 {
            w.implement(t);
        }
    }
    Some((w.out, w.splices))
}

impl Writer<'_> {
    fn token(&mut self, tok: u32) -> String {
        self.splice(tok as usize..tok as usize + 1)
    }
    fn splice(&mut self, r: Range<usize>) -> String {
        self.splices.push(r);
        format!("__s{}", self.splices.len() - 1)
    }
    fn has(&self, t: &str) -> bool {
        self.item.traits & 1 << TRAITS.iter().position(|x| *x == t).unwrap() != 0
    }
    /// Takes off attributes, unless `cfg` removed the thing.
    fn live(&self, x: u32, default: &dyn Fn(u32) -> bool) -> Option<(u32, bool)> {
        let n = self.item.ast.nodes[x as usize];
        if n.kind != Kind::With {
            return Some((x, false));
        }
        let first = self.item.ast.nodes[self.item.ast.list(n.a)[0] as usize].tok;
        (!(self.item.dead)(first)).then(|| (n.b, default(n.a)))
    }
    fn variant(&mut self, tok: u32, body: u32, default: bool) -> Option<Variant> {
        let ast = self.item.ast;
        let b = ast.nodes[body as usize];
        let shown = |tok: u32| self.item.names.get(ast.tokens.data[tok as usize]).trim_start_matches("r#").to_string();
        let mut v = Variant { shown: shown(tok), name: String::new(), fields: vec![], named: b.kind == Kind::Fields, empty: false, default };
        let mut list = vec![];
        if body != 0 {
            for &f in ast.list(b.a) {
                if let Some((f, _)) = self.live(f, &|_| false) {
                    list.push(ast.nodes[f as usize].tok);
                }
            }
        }
        v.empty = body != 0 && list.is_empty();
        for (k, tok) in list.into_iter().enumerate() {
            let start = tok as usize + 2 * v.named as usize;
            let range = start..Fragments::new(&ast.tokens).end(Fragment::Type, start)?;
            let ty = self.splice(range.clone());
            let (name, shown) = if v.named { (self.token(tok), shown(tok)) } else { (k.to_string(), String::new()) };
            v.fields.push(Field { name, shown, ty, range });
        }
        v.name = self.token(tok);
        Some(v)
    }
    /// The end of a part of the generics: a `,`, `=` or `>` outside of all brackets.
    fn part(&self, mut p: usize) -> usize {
        let t = &self.item.ast.tokens;
        let mut depth = 0;
        loop {
            match t.kind[p] {
                b'(' | b'[' | b'{' | 6 | 8 => p = t.data[p] as usize,
                b'<' => depth += 1,
                b'-' if t.joint(p) && t.kind[p + 1] == b'>' => p += 1,
                b'>' if depth > 0 => depth -= 1,
                b'>' | b',' | b'=' if depth == 0 => return p,
                0 => return p,
                _ => {}
            }
            p += 1;
        }
    }
    /// Reads `<..>` and gives the token after it.
    fn generics(&mut self, at: usize) -> Option<usize> {
        let t = &self.item.ast.tokens;
        if t.kind[at] != b'<' {
            return Some(at);
        }
        let mut p = at + 1;
        while t.kind[p] != b'>' {
            // What is dead begins at the bracket after `#`.
            let dead = (self.item.dead)(p as u32 + (t.kind[p] == b'#') as u32);
            while t.kind[p] == b'#' {
                p = t.data[p + 1] as usize + 1;
            }
            let is_const = t.kind[p] == IDENT && t.data[p] == kw::const_;
            p += is_const as usize;
            let (id, is_type) = (t.data[p], t.kind[p] == IDENT && !is_const);
            if !matches!(t.kind[p], IDENT | LIFETIME) {
                return None;
            }
            let name = self.token(p as u32);
            p += 1;
            let mut bounds = None;
            if t.kind[p] == b':' {
                let end = self.part(p + 1);
                bounds = (end > p + 1).then(|| self.splice(p + 1..end));
                p = end;
            }
            if t.kind[p] == b'=' {
                p = self.part(p + 1);
            }
            let head = if is_const { format!("const {name}") } else { name.clone() };
            if !dead {
                self.params.push(Param { name, head, bounds, is_type, id });
            }
            match t.kind[p] {
                b',' => p += 1,
                b'>' => {}
                _ => return None,
            }
        }
        Some(p + 1)
    }
    fn where_clause(&mut self, mut p: usize) {
        let t = &self.item.ast.tokens;
        if t.kind[p] == b'(' {
            p = t.data[p] as usize + 1;
        }
        if t.kind[p] != IDENT || t.data[p] != kw::where_ {
            return;
        }
        let start = p + 1;
        p = start;
        while !matches!(t.kind[p], b'{' | b';' | 0) {
            p = if matches!(t.kind[p], b'(' | b'[' | 6 | 8) { t.data[p] as usize + 1 } else { p + 1 };
            // A tuple struct's fields end a where clause only before `;`.
        }
        p -= (t.kind[p - 1] == b',') as usize;
        if p > start {
            self.wheres = Some(self.splice(start..p));
        }
    }
    fn is_generic(&self) -> bool {
        self.params.iter().any(|p| p.is_type)
    }

    /// `impl<..> Trait for Name<..> where .. {body}`, with the bound for each type parameter.
    fn head(&mut self, of: &str, bound: Option<&str>, body: &str) {
        let mut o = String::from("impl<");
        for p in &self.params {
            o += &p.head;
            let more = bound.filter(|_| p.is_type);
            match (&p.bounds, more) {
                (Some(b), Some(m)) => write!(o, ": {m} + {b}").unwrap(),
                (Some(b), None) => write!(o, ": {b}").unwrap(),
                (None, Some(m)) => write!(o, ": {m}").unwrap(),
                _ => {}
            }
            o += ", ";
        }
        write!(o, "> {of} for {}<", self.name).unwrap();
        for p in &self.params {
            write!(o, "{}, ", p.name).unwrap();
        }
        o += "> where ";
        if let Some(w) = &self.wheres {
            write!(o, "{w}, ").unwrap();
        }
        if let Some(bound) = bound {
            // Types that a parameter leads to, such as `T::Item`.
            let t = &self.item.ast.tokens;
            for f in self.variants.iter().flat_map(|v| &v.fields) {
                for p in f.range.clone() {
                    let starts = t.kind[p] == IDENT
                        && t.kind[p + 1] == b':'
                        && t.kind[p + 2] == b':'
                        && (p == f.range.start || t.kind[p - 1] != b':')
                        && self.params.iter().any(|x| x.is_type && x.id == t.data[p]);
                    if starts {
                        let mut end = p + 1;
                        while end < f.range.end && t.kind[end] == b':' && t.kind[end + 1] == b':' && t.kind[end + 2] == IDENT {
                            end += 3;
                        }
                        self.splices.push(p..end);
                        write!(o, "__s{}: {bound}, ", self.splices.len() - 1).unwrap();
                    }
                }
            }
        }
        writeln!(o, "{{ {body} }}").unwrap();
        self.out += &o;
    }

    /// `A(__self_0, ..)`, or `A { name: __self_0, .. }`
    fn pattern(v: &Variant, prefix: &str) -> String {
        let mut o = format!("Self::{}", v.name);
        Self::list(&mut o, v, |k, _| format!("{prefix}{k}"));
        o
    }
    /// The fields of a variant in its brackets.
    fn list(o: &mut String, v: &Variant, value: impl Fn(usize, &Field) -> String) {
        if v.fields.is_empty() && !v.named {
            *o += if v.empty { " {}" } else { "" };
            return;
        }
        *o += if v.named { " { " } else { "(" };
        for (k, f) in v.fields.iter().enumerate() {
            if v.named {
                write!(o, "{}: ", f.name).unwrap();
            }
            write!(o, "{}, ", value(k, f)).unwrap();
        }
        *o += if v.named { "}" } else { ")" };
    }
    /// References to field `k` of `self` and `other`.
    fn pair(&self, k: usize, f: &Field) -> (String, String) {
        if self.is_enum {
            return (format!("__self_{k}"), format!("__arg1_{k}"));
        }
        let (a, b) = if self.item.packed { ("{ ", " }") } else { ("", "") };
        (format!("&{a}self.{}{b}", f.name), format!("&{a}other.{}{b}", f.name))
    }
    /// `match` over the variants. `rest` is for those without fields, when there are several.
    fn matches(&self, two: bool, rest: &str, arm: impl Fn(&Self, &Variant) -> String) -> String {
        if !self.is_enum || (self.variants.len() == 1 && self.variants[0].fields.is_empty()) {
            return arm(self, &self.variants[0]);
        }
        let mut o = String::from(if two { "match (self, other) { " } else { "match self { " });
        let one = self.variants.len() == 1;
        for v in self.variants.iter().filter(|v| one || !v.fields.is_empty()) {
            let p = Self::pattern(v, "__self_");
            let p = if two { format!("({p}, {})", Self::pattern(v, "__arg1_")) } else { p };
            write!(o, "{p} => {}, ", arm(self, v)).unwrap();
        }
        let whole = one || (rest.is_empty() && self.variants.iter().all(|v| !v.fields.is_empty()));
        if !whole {
            write!(o, "_ => {rest}, ").unwrap();
        }
        o + "}"
    }
    /// The types of the fields, each once.
    fn asserts(&self, which: &str) -> String {
        let mut o = String::new();
        let mut seen = vec![];
        let t = &self.item.ast.tokens;
        for f in self.variants.iter().flat_map(|v| &v.fields) {
            if f.range.len() == 1 {
                if seen.contains(&t.data[f.range.start]) {
                    continue;
                }
                seen.push(t.data[f.range.start]);
            }
            write!(o, "let _: {which}<{}>; ", f.ty).unwrap();
        }
        o
    }

    fn implement(&mut self, t: &str) {
        let none = self.is_enum && self.variants.is_empty();
        let several = self.variants.len() > 1;
        let fieldless = self.variants.iter().all(|v| v.fields.is_empty());
        let name = self.name.clone();
        match t {
            "Copy" => self.head("__core::marker::Copy", Some("__core::marker::Copy"), ""),
            "ConstParamTy" => self.head("__core::marker::ConstParamTy_", Some("__core::marker::ConstParamTy_"), ""),
            "Clone" => {
                let is_union = self.item.ast.nodes[self.item.node as usize].kind == Kind::Union;
                let body = if none {
                    "match *self {}".into()
                } else if (self.has("Copy") && !self.is_generic()) || is_union {
                    self.out += "unsafe ";
                    self.head("__core::clone::TrivialClone", Some("__core::clone::TrivialClone"), "");
                    let checks =
                        if is_union { "let _: __core::clone::AssertParamIsCopy<Self>; ".into() } else { self.asserts("__core::clone::AssertParamIsClone") };
                    checks + "*self"
                } else if self.is_enum {
                    let mut o = String::from("match self { ");
                    for v in &self.variants {
                        write!(o, "{} => {name}::{}", Self::pattern(v, "__self_"), v.name).unwrap();
                        Self::list(&mut o, v, |k, _| format!("__core::clone::Clone::clone(__self_{k})"));
                        o += ", ";
                    }
                    o + "}"
                } else {
                    let mut o = name;
                    Self::list(&mut o, &self.variants[0], |k, f| format!("__core::clone::Clone::clone({})", self.pair(k, f).0));
                    o
                };
                self.head("__core::clone::Clone", Some("__core::clone::Clone"), &format!("fn clone(&self) -> Self {{ {body} }}"));
            }
            "Default" => {
                let body = match self.variants.iter().find(|v| v.default) {
                    Some(v) => format!("Self::{}", v.name),
                    None if self.is_enum => return,
                    None => {
                        let v = &self.variants[0];
                        let mut o = name;
                        Self::list(&mut o, v, |_, _| "__core::default::Default::default()".into());
                        if v.fields.is_empty() && !v.named { o + " {}" } else { o }
                    }
                };
                let bound = (!self.is_enum).then_some("__core::default::Default");
                self.head("__core::default::Default", bound, &format!("fn default() -> Self {{ {body} }}"));
            }
            "Debug" => {
                let fmt = "__core::fmt::Formatter";
                let body = if none {
                    "match *self {}".into()
                } else if self.is_enum && fieldless && several {
                    let arms: String = self.variants.iter().map(|v| format!("{} => \"{}\", ", Self::pattern(v, ""), v.shown)).collect();
                    format!("{fmt}::write_str(f, match self {{ {arms}}})")
                } else {
                    let one = |s: &Self, v: &Variant| {
                        let n = v.fields.len();
                        let mut text = v.shown.clone();
                        v.fields.iter().filter(|_| v.named).for_each(|f| text += &format!(" {}", f.shown));
                        let values: Vec<_> =
                            v.fields.iter().enumerate().map(|(k, f)| format!("{}{}", if k + 1 == n { "&" } else { "" }, s.pair(k, f).0)).collect();
                        let values = values.join(", ");
                        match n {
                            0 => format!("{fmt}::write_str(f, \"{text}\")"),
                            1..=5 => format!("{fmt}::debug_struct_field{n}_finish(f, \"{text}\", {values})"),
                            _ => format!("{fmt}::debug_struct_fields_finish(f, \"{text}\", &[{values}])"),
                        }
                    };
                    if self.is_enum && (several || !fieldless) {
                        let arms: String = self.variants.iter().map(|v| format!("{} => {}, ", Self::pattern(v, "__self_"), one(self, v))).collect();
                        format!("match self {{ {arms}}}")
                    } else {
                        one(self, &self.variants[0])
                    }
                };
                let sig = format!("fn fmt(&self, f: &mut {fmt}) -> __core::fmt::Result");
                self.head("__core::fmt::Debug", Some("__core::fmt::Debug"), &format!("{sig} {{ {body} }}"));
            }
            "PartialEq" => {
                let same = format!("{DISCR}(self) == {DISCR}(other)");
                let fields = |s: &Self, v: &Variant| {
                    let part = |(k, f)| {
                        let (a, b) = s.pair(k, f);
                        let place = |x: &str| match x.strip_prefix('&') {
                            Some(x) if s.item.packed => format!("({x})"),
                            Some(x) => x.to_string(),
                            None => x.to_string(),
                        };
                        format!("{} == {}", place(&a), place(&b))
                    };
                    let all: Vec<_> = v.fields.iter().enumerate().map(part).collect();
                    if all.is_empty() { "true".into() } else { all.join(" && ") }
                };
                let body = if none {
                    "match *self {}".into()
                } else if several && fieldless {
                    same
                } else if several {
                    format!("{same} && {}", self.matches(true, "true", fields))
                } else {
                    self.matches(true, "", fields)
                };
                let bound = Some("__core::cmp::PartialEq");
                self.head("__core::marker::StructuralPartialEq", bound, "");
                self.head("__core::cmp::PartialEq", bound, &format!("fn eq(&self, other: &Self) -> bool {{ {body} }}"));
            }
            "Eq" => {
                let checks = self.asserts("__core::cmp::AssertParamIsEq");
                let body = if checks.is_empty() { checks } else { format!("fn assert_fields_are_eq(&self) {{ {checks}}}") };
                self.head("__core::cmp::Eq", Some("__core::cmp::Eq"), &body);
            }
            "Ord" | "PartialOrd" => {
                let partial = t == "PartialOrd";
                let call = if partial { "__core::cmp::PartialOrd::partial_cmp" } else { "__core::cmp::Ord::cmp" };
                let wrap = |s: &str| if partial { format!("__core::option::Option::Some({s})") } else { s.to_string() };
                let equal = wrap(&format!("{CMP}::Equal"));
                let fields = |s: &Self, v: &Variant| {
                    let mut o = String::new();
                    for (k, f) in v.fields.iter().enumerate().rev() {
                        let (a, b) = s.pair(k, f);
                        o = if o.is_empty() { format!("{call}({a}, {b})") } else { format!("match {call}({a}, {b}) {{ {equal} => {o}, cmp => cmp, }}") };
                    }
                    if o.is_empty() { equal.clone() } else { o }
                };
                let discr = format!("{call}(&{DISCR}(self), &{DISCR}(other))");
                let body = if none {
                    "match *self {}".into()
                } else if partial && self.has("Ord") && !self.is_generic() && !(self.variants.len() == 1 && fieldless) {
                    wrap("__core::cmp::Ord::cmp(self, other)")
                } else if several && fieldless {
                    discr
                } else {
                    self.matches(true, &discr, fields)
                };
                let ret = if partial { format!("__core::option::Option<{CMP}>") } else { CMP.to_string() };
                let (of, method) = call.rsplit_once("::").unwrap();
                self.head(of, Some(of), &format!("fn {method}(&self, other: &Self) -> {ret} {{ {body} }}"));
            }
            "Hash" => {
                let call = "__core::hash::Hash::hash";
                let fields = |s: &Self, v: &Variant| {
                    let all: Vec<_> = v.fields.iter().enumerate().map(|(k, f)| format!("{call}({}, state)", s.pair(k, f).0)).collect();
                    if all.len() == 1 { all.join("") } else { format!("{{ {} }}", all.join("; ")) }
                };
                let discr = format!("{call}(&{DISCR}(self), state)");
                let body = if none {
                    "match *self {}".into()
                } else if several && fieldless {
                    discr
                } else if several {
                    format!("{discr}; {}", self.matches(false, "{}", fields))
                } else {
                    self.matches(false, "", fields)
                };
                let sig = "fn hash<__H: __core::hash::Hasher>(&self, state: &mut __H)";
                self.head("__core::hash::Hash", Some("__core::hash::Hash"), &format!("{sig} {{ {body} }}"));
            }
            _ => {}
        }
    }
}
