//! Resolves all names of a recorded build.
//!
//!     ftl-resolve LIBRARY-RECORDS RECORDS [DIRECTORY]
//!
//! With a directory, writes there what each path means, as `rustc-names` does.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use ftl_expand::recorded;
use ftl_resolve::{PRIMITIVES, Resolver, To};
use ftl_syntax::Kind;

#[global_allocator]
static ALLOC: ftl_alloc::Alloc = ftl_alloc::Alloc;

fn main() {
    std::thread::Builder::new().stack_size(1 << 30).spawn(run).unwrap().join().unwrap();
}

fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = recorded::load(Path::new(&args[0]), Path::new(&args[1]));
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    let start = Instant::now();
    let mut x = Resolver::new(&r.session);
    let collected = ms(start);
    for k in 0..r.session.crates.len() {
        x.resolve_crate(k);
    }
    let all = ms(start);
    let errors = x.errors.len();
    x.check_imports();
    println!(
        "loading {:.1} ms; collecting {} definitions {collected:.1} ms, resolving {} paths {:.1} ms; {errors} errors, and {} of imports",
        r.time.as_secs_f64() * 1e3,
        x.defs.len(),
        x.paths,
        all - collected,
        x.errors.len() - errors
    );
    x.errors.iter().for_each(|e| println!("  {e}"));
    if let Some(dir) = args.get(2) {
        for (k, c) in r.crates.iter().enumerate() {
            let stem = c.path.file_stem().unwrap().to_str().unwrap();
            std::fs::write(Path::new(dir).join(stem), names(&x, k)).unwrap();
        }
    }
}

fn names(x: &Resolver, krate: usize) -> String {
    let s = x.s;
    let place = |a: u32, tok: u32| {
        let at = s.asts[a as usize].tokens.start[tok as usize];
        let (base, file) = &s.files[s.files.partition_point(|f| f.0 <= at).max(1) - 1];
        (file.display().to_string(), at.wrapping_sub(*base))
    };
    let name = |a: u32, tok: u32| s.names.get(s.asts[a as usize].tokens.data[tok as usize]);
    let mut out = BTreeSet::new();
    for a in s.crates[krate].asts.clone().filter(|&a| s.made_by[a as usize] != ftl_expand::DERIVED) {
        let ast = &s.asts[a as usize];
        for (k, n) in ast.nodes.iter().enumerate() {
            let r = x.at(a, k as u32);
            if matches!(r.to(), To::None | To::Type) {
                continue;
            }
            let tok = match n.kind {
                Kind::Path => {
                    let list = ast.list(n.a);
                    ast.nodes[list[list.len() - 1 - r.rest()] as usize].tok
                }
                // `Foo { name }`, and constants in patterns.
                Kind::FieldInit => n.tok,
                Kind::Bind if matches!(r.to(), To::Def(_)) => n.tok,
                _ => continue,
            };
            let what = match r.to() {
                To::Def(d) => {
                    let d = &x.defs[d as usize];
                    if d.kind == Kind::File {
                        format!("crate {}", s.crates[d.krate as usize].unit.name)
                    } else {
                        let tok = s.asts[d.ast as usize].nodes[d.node as usize].tok;
                        format!("def {} {}", name(d.ast, tok), place(d.ast, tok).0)
                    }
                }
                To::Primitive(p) => format!("prim {}", PRIMITIVES[p as usize]),
                To::SelfType(_) => "self".into(),
                To::Param(p) => format!("param {}", name(x.locals[p as usize].0, x.locals[p as usize].1)),
                To::Local(l) => {
                    let (a, tok) = x.locals[l as usize];
                    let (file, at) = place(a, tok);
                    format!("local {file}:{at}")
                }
                _ => continue,
            };
            let (file, at) = place(a, tok);
            out.insert(format!("{file}:{at}\t{}\t{what}\n", name(a, tok)));
        }
    }
    out.into_iter().collect()
}
