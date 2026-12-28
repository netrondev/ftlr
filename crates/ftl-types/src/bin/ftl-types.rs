//! Finds the types in all bodies of a recorded build.
//!
//!     ftl-types LIBRARY-RECORDS RECORDS [DIRECTORY]
//!
//! With a directory, writes there the type of each local and the method of each call, as
//! `rustc-names` does.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

use ftl_expand::recorded;
use ftl_resolve::Resolver;
use ftl_syntax::Kind;
use ftl_types::check::Body;
use ftl_types::items::Cx;

#[global_allocator]
static ALLOC: ftl_alloc::Alloc = ftl_alloc::Alloc;

fn main() {
    std::thread::Builder::new().stack_size(1 << 26).spawn(run).unwrap().join().unwrap();
}

fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = recorded::load(Path::new(&args[0]), Path::new(&args[1]));
    let s = &r.session;
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    let start = Instant::now();
    let mut x = Resolver::new(s);
    for k in 0..s.crates.len() {
        x.resolve_crate(k);
    }
    for e in &s.errors {
        println!("error: {e:?}");
    }
    let resolved = ms(start);
    let mut c = Cx::new(x);
    let indexed = ms(start);
    let place = |a: u32, tok: u32| {
        let at = s.asts[a as usize].tokens.start[tok as usize];
        if at as usize >= s.text.len() {
            return "?:0".to_string();
        }
        let (base, file) = &s.files[s.files.partition_point(|f| f.0 <= at).max(1) - 1];
        format!("{}:{}", file.display(), at.wrapping_sub(*base))
    };
    let name = |a: u32, tok: u32| s.names.get(s.asts[a as usize].tokens.data[tok as usize]).to_string();
    let mut b = Body::default();
    let mut out: Vec<BTreeSet<String>> = vec![BTreeSet::new(); s.crates.len()];
    let (mut bodies, mut clean, mut writing) = (0, 0, 0.0);
    // Of the standard library, and of everything else.
    let mut parts = [(0, 0.0); 2];
    let mut crates = vec![(0, 0.0, 0); s.crates.len()];
    let mut why: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let only = std::env::var("FTL_ONLY").ok();
    let (mut nodes, mut missing) = (0, BTreeMap::new());
    let trace = std::env::var_os("FTL_TRACE").is_some();
    for d in 1..c.r.defs.len() as u32 {
        let def = c.r.defs[d as usize];
        let l = |k: usize| s.asts[def.ast as usize].list(s.asts[def.ast as usize].nodes[def.node as usize].a)[k];
        let has = match def.kind {
            Kind::Fn => l(4) != 0,
            Kind::Const => l(3) != 0,
            Kind::Static => l(2) != 0,
            _ => false,
        };
        if !has || only.as_ref().is_some_and(|o| *o != s.crates[def.krate as usize].unit.name) {
            continue;
        }
        bodies += 1;
        let ast = &s.asts[def.ast as usize];
        if trace {
            // Counting lines for each of them would take longer than checking them.
            eprintln!("{} {}", place(def.ast, ast.nodes[def.node as usize].tok), s.names.get(def.name));
        }
        let (t, types) = (Instant::now(), c.t.kinds.len());
        c.body(d, &mut b);
        let of = &mut crates[def.krate as usize];
        *of = (of.0 + 1, of.1 + ms(t), of.2 + c.t.kinds.len() - types);
        let part = &mut parts[(def.krate as usize >= r.number) as usize];
        *part = (part.0 + 1, part.1 + ms(t));
        let place_of_body = || s.locate(ast.tokens.start[ast.nodes[def.node as usize].tok as usize]);
        for (what, list) in [("unmet bound", std::mem::take(&mut c.i.failed)), ("undecided bound", std::mem::take(&mut c.i.pending))] {
            for w in list {
                why.entry(what.to_string()).or_default().0 += 1;
                if std::env::var("FTL_WHY").is_ok_and(|w| what.contains(&w)) {
                    println!("{what}: {} {}", place_of_body(), c.show_need(w));
                }
            }
        }
        if ms(t) > 20.0 {
            println!("slow: {} {} {:.0} ms", s.locate(ast.tokens.start[ast.nodes[def.node as usize].tok as usize]), s.names.get(def.name), ms(t));
        }
        clean += b.errors.is_empty() as usize;
        for (a, n, what) in &b.errors {
            let (a, n) = (*a, *n);
            // Without the types.
            let e = why.entry(what.split(['`', ':']).next().unwrap_or("").trim_end().to_string()).or_default();
            e.0 += 1;
            if std::env::var("FTL_WHY").is_ok_and(|w| what.contains(&w)) {
                let tok = s.asts[a as usize].nodes[n as usize].tok;
                let at = s.asts[a as usize].tokens.start[tok as usize];
                println!(
                    "{what}: {} {} in {}",
                    s.locate(at),
                    if s.asts[a as usize].tokens.kind[tok as usize] == 1 { name(a, tok) } else { String::new() },
                    place_of_body()
                );
            }
        }
        nodes += b.tree.exprs.len();
        for e in &b.tree.exprs {
            if let ftl_types::tree::E::Missing(w) = e.e {
                *missing.entry(w).or_insert(0) += 1;
            }
        }
        if args.len() < 3 {
            continue;
        }
        let t = Instant::now();
        // The impls that derives write have no place in a file.
        if s.made_by[def.ast as usize] != ftl_expand::DERIVED {
            let o = &mut out[def.krate as usize];
            for &l in &b.mine {
                let (a, tok) = c.r.locals[l as usize];
                o.insert(format!("{}\t{}\tlocal {}\n", place(a, tok), name(a, tok), c.show(b.locals[l as usize])));
            }
            for &(a, n, item) in &b.found {
                let ast = &s.asts[a as usize];
                let m = ast.nodes[n as usize];
                let tok = if m.kind == Kind::Path { ast.nodes[*ast.list(m.a).last().unwrap() as usize].tok } else { m.tok };
                let e = c.r.defs[item as usize];
                let file = place(e.ast, s.asts[e.ast as usize].nodes[e.node as usize].tok);
                o.insert(format!("{}\t{}\tdef {} {}\n", place(a, tok), name(a, tok), s.names.get(e.name), file.rsplit_once(':').unwrap().0));
            }
        }
        writing += ms(t);
    }
    if std::env::var_os("FTL_CRATES").is_some() {
        for (k, (n, t, types)) in crates.iter().enumerate() {
            println!("crate {}: {n} bodies {t:.0} ms {types} types", s.crates[k].unit.name);
        }
    }
    println!(
        "loading {:.0} ms, resolving {resolved:.0} ms, sorting impls {:.0} ms, {bodies} bodies {:.0} ms; {clean} without errors; {} types",
        r.time.as_secs_f64() * 1e3,
        indexed - resolved,
        ms(start) - indexed - writing,
        c.t.kinds.len()
    );
    println!("  standard library: {} bodies {:.0} ms; the rest: {} bodies {:.0} ms", parts[0].0, parts[0].1, parts[1].0, parts[1].1);
    println!("  {nodes} expressions; without a meaning: {missing:?}");
    for (w, n) in &why {
        println!("  {:6} {w}", n.0);
    }
    if let Some(dir) = args.get(2) {
        for ((k, c), o) in r.crates.iter().enumerate().zip(&out) {
            let _ = k;
            std::fs::write(Path::new(dir).join(c.path.file_stem().unwrap()), o.iter().cloned().collect::<String>()).unwrap();
        }
    }
}
