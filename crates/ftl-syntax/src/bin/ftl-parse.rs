//! Parses files and says how long that took. Directories are searched for `.rs` files.

use std::path::{Path, PathBuf};
use std::time::Instant;

fn find(p: &Path, out: &mut Vec<PathBuf>) {
    if p.is_dir() {
        let mut all: Vec<_> = std::fs::read_dir(p).unwrap().map(|e| e.unwrap().path()).collect();
        all.sort();
        all.iter().filter(|p| !p.is_symlink()).for_each(|p| find(p, out));
    } else if p.extension().is_some_and(|e| e == "rs") {
        out.push(p.into());
    }
}

fn main() {
    let mut files = vec![];
    std::env::args().skip(1).for_each(|a| find(Path::new(&a), &mut files));
    let texts: Vec<_> = files.iter().filter_map(|f| Some((f, std::fs::read_to_string(f).ok()?))).collect();
    let bytes: usize = texts.iter().map(|t| t.1.len()).sum();
    let lines: usize = texts.iter().map(|t| t.1.lines().count()).sum();
    let mut names = ftl_syntax::Names::default();
    let (mut tokens, mut nodes, mut failed) = (0, 0, vec![]);
    let start = Instant::now();
    for (f, t) in &texts {
        match ftl_syntax::parse(t, &mut names) {
            Ok(a) => {
                tokens += a.tokens.kind.len();
                nodes += a.nodes.len();
            }
            Err(e) => failed.push((f, t, e)),
        }
    }
    let time = start.elapsed().as_secs_f64();
    for (f, t, e) in &failed {
        let line = t.as_bytes()[..e.at as usize].iter().filter(|&&b| b == b'\n').count();
        println!("{}:{}: {} | {}", f.display(), line + 1, e.what, t.lines().nth(line).unwrap_or("").trim());
    }
    println!(
        "{} files, {} failed, {lines} lines, {bytes} bytes, {tokens} tokens, {nodes} nodes, {} names: {:.1} ms, {:.1} million lines/s",
        texts.len(),
        failed.len(),
        names.len(),
        time * 1e3,
        lines as f64 / time / 1e6
    );
}
