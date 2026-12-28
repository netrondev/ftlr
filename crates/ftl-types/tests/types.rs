//! The types of locals and the methods of calls in small crates.

use std::path::Path;

use ftl_expand::{Session, Unit};
use ftl_resolve::Resolver;
use ftl_syntax::Kind;
use ftl_types::check::Body;
use ftl_types::items::Cx;

/// As much of the core library as the tests need.
const CORE: &str = r#"
#[lang = "sized"] pub trait Sized {}
#[lang = "copy"] pub trait Copy {}
#[lang = "deref"] pub trait Deref { #[lang = "deref_target"] type Target: ?Sized; fn deref(&self) -> &Self::Target; }
#[lang = "fn_once"] pub trait FnOnce<A> { #[lang = "fn_once_output"] type Output; }
#[lang = "fn_mut"] pub trait FnMut<A>: FnOnce<A> {}
#[lang = "fn"] pub trait Fn<A>: FnMut<A> {}
#[lang = "add"] pub trait Add<R = Self> { type Output; fn add(self, r: R) -> Self::Output; }
#[lang = "iterator"] pub trait Iterator {
    type Item;
    #[lang = "next"] fn next(&mut self) -> Option<Self::Item>;
    fn map<B, F: FnMut(Self::Item) -> B>(self, f: F) -> Map<Self, F> { loop {} }
    fn collect<C: FromIterator<Self::Item>>(self) -> C { loop {} }
}
pub trait IntoIterator { type Item; type IntoIter: Iterator<Item = Self::Item>; #[lang = "into_iter"] fn into_iter(self) -> Self::IntoIter; }
impl<I: Iterator> IntoIterator for I { type Item = I::Item; type IntoIter = I; fn into_iter(self) -> I { self } }
pub trait FromIterator<A> {}
pub enum Option<T> { #[lang = "None"] None, Some(T) }
pub struct Map<I, F> { i: I, f: F }
impl<B, I: Iterator, F: FnMut(I::Item) -> B> Iterator for Map<I, F> { type Item = B; fn next(&mut self) -> Option<B> { loop {} } }
pub struct Box<T: ?Sized>(*const T);
impl<T> Box<T> { pub fn new(t: T) -> Box<T> { loop {} } }
impl<T: ?Sized> Deref for Box<T> { type Target = T; fn deref(&self) -> &T { loop {} } }
pub struct Vec<T>(*const T);
impl<T> Vec<T> { pub fn new() -> Vec<T> { loop {} } pub fn push(&mut self, t: T) {} }
impl<T> Deref for Vec<T> { type Target = [T]; fn deref(&self) -> &[T] { loop {} } }
impl<T> FromIterator<T> for Vec<T> {}
impl<T> [T] { pub fn len(&self) -> usize { 0 } pub fn iter(&self) -> Iter<T> { loop {} } }
pub struct Iter<T>(*const T);
impl<T> Iterator for Iter<T> { type Item = &T; fn next(&mut self) -> Option<&T> { loop {} } }
"#;

/// Checks a program and gives `name: type` for each local, `name -> line:method` for each call
/// that has to be looked up, and what is wrong.
fn check(test: &str, program: &str) -> String {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::default();
    let mut deps = vec![];
    for (name, text) in [("lib", CORE.to_string()), ("main", format!("use lib::*;{program}"))] {
        let root = dir.join(format!("{name}.rs"));
        std::fs::write(&root, text).unwrap();
        let k = s.load(Unit { name: name.to_string(), root, edition: 2021, deps: deps.clone(), ..Unit::default() });
        deps.push((name.to_string(), k));
    }
    let mut x = Resolver::new(&s);
    x.resolve_crate(0);
    x.resolve_crate(1);
    assert_eq!((&s.errors, &x.errors), (&vec![], &vec![]));
    let mut c = Cx::new(x);
    let mut b = Body::default();
    let mut out = vec![];
    for d in 1..c.r.defs.len() as u32 {
        let def = c.r.defs[d as usize];
        if def.krate != 1 || def.kind != Kind::Fn {
            continue;
        }
        c.body(d, &mut b);
        for &l in &b.mine {
            let (a, tok) = c.r.locals[l as usize];
            out.push(format!("{}: {}", s.names.get(s.asts[a as usize].tokens.data[tok as usize]), c.show(b.locals[l as usize])));
        }
        for &(_, _, m) in &b.found {
            let parent = c.r.defs[c.r.defs[m as usize].parent as usize];
            out.push(format!("{} of {:?}", s.names.get(c.r.defs[m as usize].name), parent.kind));
        }
        out.extend(b.errors.iter().map(|e| format!("error: {}", e.2)));
        for w in std::mem::take(&mut c.i.failed).into_iter().chain(std::mem::take(&mut c.i.pending)) {
            out.push(format!("open: {}", c.show_need(w)));
        }
    }
    out.join("; ")
}

#[test]
fn literals_get_their_type_from_use() {
    assert_eq!(check("literals", "fn f() { let a = 1; let b: u8 = a; let c = 2; let d = 1.5; let e = c as u8; }"), "a: u8; b: u8; c: i32; d: f64; e: u8");
}

#[test]
fn closures_and_iterators() {
    let p = "fn f(v: Vec<u16>) { let n = 1; let w: Vec<_> = v.iter().map(|x| (*x, n)).collect(); let k = w.len(); }";
    assert_eq!(check("closures", p), "v: Vec<u16>; n: i32; x: &u16; w: Vec<(u16, i32)>; k: usize; iter of Impl; map of Trait; collect of Trait; len of Impl");
}

#[test]
fn own_methods_come_before_those_of_traits() {
    let p = "struct A; impl A { fn m(&self) -> u8 { 0 } } trait T { fn m(&self) -> u16; fn n(self) -> u32; }
        impl T for A { fn m(&self) -> u16 { 1 } fn n(self) -> u32 { 2 } }
        fn f(a: Box<A>) { let x = a.m(); let y = T::m(&*a); let z = A.n(); }";
    let out = check("methods", p);
    assert!(out.ends_with("a: Box<A>; x: u8; y: u16; z: u32; m of Impl; m of Trait; n of Trait"), "{out}");
}

#[test]
fn private_methods_are_passed_over() {
    let p =
        "mod m { pub struct A; impl A { fn v(&self) -> u8 { 0 } } } trait T { fn v(&self) -> u16 { 1 } } impl T for m::A {} fn f(a: m::A) { let x = a.v(); }";
    let out = check("private", p);
    assert!(out.ends_with("x: u16; v of Trait"), "{out}");
}

#[test]
fn patterns_go_through_references() {
    let p = "fn f(o: &Option<(u8, Box<i64>)>, s: &[u32]) { match o { Option::Some((a, b)) => {} Option::None => {} } if let [x, .., &y] = s { let r @ [..] = s; } }";
    assert_eq!(check("patterns", p), "o: &Option<(u8, Box<i64>)>; s: &[u32]; a: &u8; b: &Box<i64>; x: &u32; y: u32; r: &[u32]");
}

#[test]
fn associated_types_through_bounds() {
    let p = "fn f<I: Iterator<Item = u8>, J: IntoIterator>(mut i: I, j: J) where J::Item: Add { let a = i.next(); for x in j { let y = x.add(x); } }";
    assert_eq!(check("bounds", p), "i: I; j: J; a: Option<u8>; x: <J>::Item; y: <<J>::Item>::Output; next of Trait; add of Trait");
}

#[test]
fn values_become_trait_objects() {
    let p = "trait T { fn m(&self) -> u8; } impl T for u32 { fn m(&self) -> u8 { 0 } }
        fn f() { let b: Box<dyn T> = Box::new(7u32); let c = b.m(); let g: &dyn Fn(u8) -> u8 = &|x| x; let p: fn(u8) -> u16 = |x| 1; }";
    let out = check("objects", p);
    assert!(out.ends_with("b: Box<dyn T>; c: u8; x: u8; g: &dyn Fn; x: u8; p: fn(u8, u16); new of Impl; m of Trait"), "{out}");
}

#[test]
fn mistakes_are_noticed() {
    assert_eq!(
        check("mistakes", "fn f() { let a: u8 = \"\"; a.nothing(); }"),
        "a: u8; error: mismatched types: expected `u8`, found `&str`; error: no method `nothing` for `u8`"
    );
}
