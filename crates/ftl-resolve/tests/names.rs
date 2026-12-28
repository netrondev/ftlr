//! What paths in small crates lead to.

use std::path::Path;

use ftl_expand::{Session, Unit};
use ftl_resolve::{PRIMITIVES, Resolver, To};
use ftl_syntax::Kind;

/// Loads crates, each of which can use those before it, and gives every path of the last one with
/// what it means. Things are written as `line:name`.
fn resolve(test: &str, crates: &[(&str, &str)]) -> Vec<String> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::default();
    let mut deps = vec![];
    for (name, text) in crates {
        let root = dir.join(format!("{name}.rs"));
        std::fs::write(&root, text).unwrap();
        let k = s.load(Unit { name: name.to_string(), root, edition: 2021, deps: deps.clone(), ..Unit::default() });
        deps.push((name.to_string(), k));
    }
    assert_eq!(s.errors, Vec::<String>::new());
    let mut x = Resolver::new(&s);
    for k in 0..crates.len() {
        x.resolve_crate(k);
    }
    x.check_imports();
    let mut out = x.errors.clone();
    let show = |a: u32, tok: u32| {
        let t = &s.asts[a as usize].tokens;
        let line = s.locate(t.start[tok as usize]);
        format!("{}:{}", line.rsplit(':').nth(1).unwrap_or("?"), s.names.get(t.data[tok as usize]))
    };
    for a in s.crates.last().unwrap().asts.clone() {
        let ast = &s.asts[a as usize];
        for (k, n) in ast.nodes.iter().enumerate() {
            let r = x.at(a, k as u32);
            if !matches!(n.kind, Kind::Path | Kind::FieldInit) || r.to() == To::None {
                continue;
            }
            let to = match r.to() {
                To::Def(d) if x.defs[d as usize].kind == Kind::File => "crate".into(),
                To::Def(d) => {
                    let d = x.defs[d as usize];
                    format!("{:?} {}", d.kind, show(d.ast, s.asts[d.ast as usize].nodes[d.node as usize].tok))
                }
                To::Primitive(p) => PRIMITIVES[p as usize].into(),
                To::Param(p) => format!("param {}", show(x.locals[p as usize].0, x.locals[p as usize].1)),
                To::Local(p) => format!("local {}", show(x.locals[p as usize].0, x.locals[p as usize].1)),
                To::SelfType(_) => "Self".into(),
                _ => "type".into(),
            };
            let rest = if r.rest() > 0 { format!(" +{}", r.rest()) } else { String::new() };
            out.push(format!("{} = {to}{rest}", show(a, n.tok)));
        }
    }
    out
}

#[test]
fn locals_and_items() {
    let r = resolve("locals", &[("a", "const C: u8 = 1;\nfn f(x: u8) {\nlet x = x;\nmatch x { C => x, y => y };\nfn g() { C; }\ng();\n}")]);
    assert_eq!(r, ["1:u8 = u8", "2:u8 = u8", "3:x = local 2:x", "4:x = local 3:x", "4:x = local 3:x", "4:y = local 4:y", "5:C = Const 1:C", "6:g = Fn 5:g"]);
}

#[test]
fn fields_variants_and_generics() {
    let text = "struct S<T> {\na: T,\nb: E }\nenum E { A(u8),\nB { x: bool } }\nimpl<T> S<T> {\nfn n(a: T) -> Self { let b = E::A;\nS { a, b } } }";
    let r = resolve("fields", &[("a", text)]);
    for want in [
        "2:T = param 1:T",
        "3:E = Enum 4:E",
        "4:u8 = u8",
        "5:bool = bool",
        "7:T = param 6:T",
        "7:Self = Self",
        "7:E = Variant 4:A",
        "8:a = local 7:a",
        "8:b = local 7:b",
    ] {
        assert!(r.iter().any(|r| r == want), "{want} is not in {r:?}");
    }
}

#[test]
fn imports_globs_and_cycles() {
    let text = "mod a { pub use super::b::*; pub struct X; }\nmod b { pub use super::a::*; pub struct Y;\nstruct Hidden; }\nuse a::{Y, X as Z};\nuse b::*;\nstruct Hidden;\nfn f(_: Y, _: Z,\n_: X, _: Hidden) {}";
    let r = resolve("globs", &[("a", text)]);
    assert_eq!(r, ["7:Y = Struct 2:Y", "7:Z = Struct 1:X", "8:X = Struct 1:X", "8:Hidden = Struct 6:Hidden"]);
}

#[test]
fn other_crates_and_dollar_crate() {
    let a = "pub mod m { pub fn f() {} }\n#[macro_export] macro_rules! call { () => { $crate::m::f() } }";
    let r = resolve("crates", &[("a", a), ("b", "mod m {}\nfn g() { a::call!();\na::m::f(); }")]);
    assert_eq!(r.len(), 2, "{r:?}");
    assert!(r.iter().all(|r| r.ends_with("= Fn 1:f")), "{r:?}");
}

#[test]
fn macros_do_not_capture_locals() {
    let r = resolve("hygiene", &[("a", "macro_rules! m { ($e:expr) => { {\nlet x = 1; $e + x } } }\nfn f() {\nlet x = 2;\nm!(x); }")]);
    assert_eq!(r, ["5:x = local 4:x", "2:x = local 2:x"]);
    // One that is defined after a local sees it.
    let r = resolve("inner", &[("a", "fn f() {\nlet x = 2;\nmacro_rules! m { () => { x } }\nlet x = 3;\nm!();\nx; }")]);
    assert_eq!(r, ["6:x = local 4:x", "3:x = local 2:x"]);
}

#[test]
fn what_is_left_to_type_checking() {
    let r = resolve(
        "rest",
        &[(
            "a",
            "mod str { pub struct Q; }\ntrait T { type A; fn n(); }\nfn f<X: T>(_: str, _: str::Q,\n_: X::A) { u8::MAX;\n<X as T>::n(); <X>::n(); T::n(); }",
        )],
    );
    for want in ["3:str = str", "3:str = Struct 1:Q", "4:X = param 3:X +1", "4:u8 = u8 +1", "5:T = Fn 2:n"] {
        assert!(r.iter().any(|r| r == want), "{want} is not in {r:?}");
    }
    assert_eq!(r.iter().filter(|r| r.contains("Fn 2:n")).count(), 2, "{r:?}");
    assert_eq!(r.iter().filter(|r| r.ends_with("= type +1")).count(), 1, "{r:?}");
}

#[test]
fn unknown_names_are_reported() {
    let r = resolve("unknown", &[("a", "use nowhere::X;\nfn f() { y; }")]);
    let text = r.join("\n");
    assert!(text.contains("a.rs:1:14: nothing to import with the name `X`") && text.contains("a.rs:2:10: cannot find `y`"), "{text}");
}
