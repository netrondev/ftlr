//! Loads the crates that `cargo build` compiled, from recorded rustc command lines, and checks the
//! result against rustc's own expansion of them.
//!
//!     ftl-expand [--check] LIBRARY-RECORDS RECORDS [CRATE]

use std::collections::BTreeMap;
use std::path::Path;

use ftl_expand::{Session, recorded};
use ftl_syntax::Kind as K;

/// The names of all items, with how often each occurs.
fn items(s: &Session, asts: impl Iterator<Item = u32>) -> BTreeMap<String, i32> {
    let mut out = BTreeMap::new();
    for a in asts {
        let ast = &s.asts[a as usize];
        for n in &ast.nodes {
            let named = matches!(n.kind, K::Fn | K::Struct | K::Union | K::Enum | K::Variant | K::Trait | K::Const | K::Static | K::TypeAlias | K::Mod);
            if !(named || matches!(n.kind, K::Impl | K::Match | K::Let | K::Closure)) || s.is_dead(a, n.tok) {
                continue;
            }
            let name = if named { s.names.get(ast.tokens.data[n.tok as usize]).trim_start_matches("r#") } else { "" };
            *out.entry(format!("{:?} {name}", n.kind)).or_default() += 1;
        }
    }
    out
}

#[global_allocator]
static ALLOC: ftl_alloc::Alloc = ftl_alloc::Alloc;

fn main() {
    // Macros call each other deeply.
    std::thread::Builder::new().stack_size(1 << 30).spawn(run).unwrap().join().unwrap();
}

fn run() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let check = args[0] == "--check";
    args.drain(..check as usize);
    let r = recorded::load(Path::new(&args[0]), Path::new(&args[1]));
    let (s, order, library) = (r.session, r.crates, r.library);
    let time = r.time;
    let nodes: usize = s.asts.iter().map(|a| a.nodes.len()).sum();
    let lines = s.text.bytes().filter(|&b| b == b'\n').count();
    println!(
        "{} crates, {} files, {lines} lines, {} expansions, {} trees, {nodes} nodes, {} errors: {:.1} ms, of which {:.1} for the standard library",
        s.crates.len(),
        s.files.len(),
        s.expansions,
        s.asts.len(),
        s.errors.len(),
        time.as_secs_f64() * 1e3,
        library.as_secs_f64() * 1e3
    );
    for e in s.errors.iter().take(40) {
        println!("  {}", e.chars().take(400).collect::<String>());
    }
    if !check {
        return;
    }
    let (mut same, mut total) = (0, 0);
    for (r, k) in order.iter().zip(0..) {
        if args.get(2).is_some_and(|n| *n != r.unit.name) {
            continue;
        }
        let ours = items(&s, s.crates[k].asts.clone());
        let text = std::fs::read_to_string(r.path.with_extension("rs")).unwrap();
        let mut t = Session::default();
        let ast = match ftl_syntax::parse(&text, &mut t.names) {
            Ok(a) => a,
            Err(e) => {
                println!("{}: rustc's output: {} at {}", r.unit.name, e.what, e.at);
                continue;
            }
        };
        t.asts.push(ast);
        t.dead.push(vec![]);
        let theirs = items(&t, 0..1);
        let mut diff = vec![];
        for (k, &n) in &ours {
            let m = theirs.get(k).copied().unwrap_or(0);
            total += n.max(m);
            same += n.min(m);
            if n != m {
                diff.push(format!("{k}: {n} not {m}"));
            }
        }
        for (k, m) in theirs.iter().filter(|(k, _)| !ours.contains_key(*k)) {
            total += m;
            diff.push(format!("{k}: 0 not {m}"));
        }
        if !diff.is_empty() {
            println!(
                "{}: {} differences: {}",
                r.unit.name,
                diff.len(),
                diff.iter().take(if args.len() > 2 { 200 } else { 6 }).cloned().collect::<Vec<_>>().join(", ")
            );
        }
    }
    println!("{same} of {total} items, matches, lets and closures agree with rustc");
}
