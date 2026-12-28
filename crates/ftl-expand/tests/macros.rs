//! Small crates, and what is left of them after expansion.

use ftl_expand::{Session, Unit};
use ftl_syntax::Kind;

/// Writes the files and loads the first as a crate.
fn load(name: &str, files: &[(&str, &str)]) -> Session {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let mut s = Session::default();
    let cfg = vec![("yes".to_string(), None), ("feature".into(), Some("a".into()))];
    s.load(Unit { name: name.into(), root: dir.join(files[0].0), edition: 2021, cfg, ..Unit::default() });
    s
}
/// The tokens of each expansion, without spaces.
fn expansions(name: &str, text: &str) -> Vec<String> {
    let s = load(name, &[("lib.rs", text)]);
    assert_eq!(s.errors, Vec::<String>::new());
    (1..s.asts.len()).map(|a| s.show(&s.asts[a].tokens).replace(' ', "")).collect()
}
/// Names of the functions that remain.
fn functions(s: &Session) -> Vec<String> {
    let mut out = vec![];
    for (k, a) in s.asts.iter().enumerate() {
        let live = a.nodes.iter().filter(|n| n.kind == Kind::Fn && !s.is_dead(k as u32, n.tok));
        out.extend(live.map(|n| s.names.get(a.tokens.data[n.tok as usize]).to_string()));
    }
    out.sort();
    out
}

#[test]
fn fragments_and_repetition() {
    let e = expansions("rep", "macro_rules! m { ($($k:ident = $v:expr),* $(,)?) => { $(const $k: u8 = $v * 2;)* } } m!(A = 1 + 1, B = 3,);");
    assert_eq!(e, ["constA:u8=«1+1»*2;constB:u8=3*2;"]);
    let e = expansions("nest", "macro_rules! m { ($($f:ident: [$($t:ty),*]);*) => { $(fn $f($(_: $t),*) {})* } } m!(f: [u8, Vec<u8>]; g: []);");
    assert_eq!(e, ["fnf(_:u8,_:‹Vec<u8>»){}fng(){}"]);
}

#[test]
fn the_first_rule_that_matches() {
    let rules = "macro_rules! m { (a::b) => { fn one() {} }; ($a:ident : $b:ident) => { fn two() {} }; ($($t:tt)*) => { fn three() {} } }";
    let e = expansions("rules", &format!("{rules} m!(a::b); m!(a: b); m!(a:: c);"));
    assert_eq!(e, ["fnone(){}", "fntwo(){}", "fnthree(){}"]);
}

#[test]
fn recursion_and_macros_that_define_macros() {
    let e = expansions("rec", "macro_rules! n { ($x:ident $($r:ident)*) => { fn $x() {} n!($($r)*); }; () => {} } n!(a b);");
    assert_eq!(e, ["fna(){}n!(b);", "fnb(){}n!();", ""]);
    let e = expansions("def", "macro_rules! d { ($n:ident) => { macro_rules! $n { ($$x:ident) => { fn $$x() {} } } } } d!(k); k!(z);");
    assert_eq!(e.last().unwrap(), "fnz(){}");
}

#[test]
fn documentation_is_an_attribute() {
    let e = expansions("doc", "macro_rules! m { ($(#[$a:meta])* $n:ident) => { $(#[$a])* fn $n() {} } } m!(/// text\n f);");
    assert!(e[0].starts_with("#[doc=") && e[0].ends_with("]fnf(){}"), "{e:?}");
}

#[test]
fn scopes() {
    let m = |k: &str| format!("macro_rules! m {{ () => {{ const {k}: u8 = 1; }} }}");
    // The inner definition ends with its module; the last one wins after it.
    let e = expansions("scope", &format!("{} mod x {{ {} m!(); }} m!(); {} m!();", m("A"), m("B"), m("C")));
    assert_eq!(e, ["constB:u8=1;", "constA:u8=1;", "constC:u8=1;"]);
}

#[test]
fn files_and_conditions() {
    let root = "#[macro_use] mod a; mod b { #[path = \"q.rs\"] mod c; } mk!(from_a); #[cfg(no)] mod gone;
        #[cfg(all(yes, not(no), any(no, feature = \"a\")))] fn kept() {}
        #[cfg(feature = \"z\")] fn dropped() {}
        #[cfg_attr(yes, cfg(no))] fn also_dropped() {}";
    let s = load(
        "files",
        &[
            ("lib.rs", root),
            ("a/mod.rs", "macro_rules! mk { ($n:ident) => { fn $n() {} } } mod inner;"),
            ("a/inner.rs", "fn inner() {}"),
            ("b/q.rs", "fn q() {} #[test] fn t() {}"),
        ],
    );
    assert_eq!(s.errors, Vec::<String>::new());
    assert_eq!(functions(&s), ["from_a", "inner", "kept", "q"]);
}

/// Each of two modules has a macro `each`, in files that are read after those that use it. `a` is also in sight of
/// `b`, by a `use` of everything.
#[test]
fn macros_of_files_to_come() {
    let both = "mod user; mod parts; use crate::all::*;";
    let user = "use super::parts::inner::each; each!(two);";
    let parts = |k: &str| format!("pub(crate) mod inner {{ macro_rules! each {{ ($n:ident) => {{ fn {k}() {{}} }} }} pub(crate) use each; }}");
    let s = load(
        "to_come",
        &[
            ("lib.rs", "mod a; mod b; mod all { pub use crate::{a::*, b::*}; }"),
            ("a/mod.rs", both),
            ("a/user.rs", user),
            ("a/parts.rs", &parts("of_a")),
            ("b/mod.rs", both),
            ("b/user.rs", user),
            ("b/parts.rs", &parts("of_b")),
        ],
    );
    assert_eq!(s.errors, Vec::<String>::new());
    assert_eq!(functions(&s), ["of_a", "of_b"]);
}

#[test]
fn errors_name_the_place() {
    let s = load("errors", &[("lib.rs", "macro_rules! m { (a) => {} }\nm!(b);\nunknown!();\nmacro_rules! l { () => { l!(); } }\nl!();")]);
    let text = s.errors.join("\n");
    for want in ["lib.rs:2:1: in m!: no rule matches", "lib.rs:3:1: unknown macro", "nested too deeply"] {
        assert!(text.contains(want), "{text}");
    }
}

#[test]
fn tokens_know_their_expansion() {
    let s = load("hygiene", &[("lib.rs", "macro_rules! m { ($e:expr) => { { let x = 1; $e } } } fn f() { let x = 2; m!(x); }")]);
    let t = &s.asts[1].tokens;
    let from: Vec<u32> = (0..t.len()).filter(|&k| t.kind[k] == 1 && s.names.get(t.data[k]) == "x").map(|k| t.from[k]).collect();
    assert_eq!(from, [1, 0]);
}
