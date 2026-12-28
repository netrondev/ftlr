//! Loads all crates of a recorded `cargo build`: a directory with the command line (`.args`: the
//! directory and the arguments of rustc, separated by NUL) and environment (`.env`) of each call.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::{Session, Unit};

pub struct Recorded {
    pub session: Session,
    /// In the order of `Session::crates`.
    pub crates: Vec<Record>,
    pub time: Duration,
    /// How much of the time was for the standard library.
    pub library: Duration,
    /// How many of the crates are the standard library.
    pub number: usize,
}

fn cfg(s: &str) -> (String, Option<String>) {
    match s.split_once('=') {
        Some((n, v)) => (n.into(), Some(v.trim_matches('"').into())),
        None => (s.into(), None),
    }
}

pub struct Record {
    pub unit: Unit,
    /// What `--extern` refers to it by.
    pub hash: String,
    pub externs: Vec<(String, String)>,
    panic: String,
    /// Its directory, if its files are named from there.
    base: Option<PathBuf>,
    /// The file that has the command line.
    pub path: PathBuf,
}

fn record(p: &Path) -> Record {
    let text = std::fs::read_to_string(p).unwrap();
    let args: Vec<&str> = text.split('\0').collect();
    let mut r = Record { unit: Unit::default(), hash: String::new(), externs: vec![], base: None, panic: "unwind".into(), path: p.into() };
    r.unit.edition = 2015;
    for (k, a) in args.iter().enumerate().skip(1) {
        let next = args.get(k + 1).copied().unwrap_or("");
        if let Some(e) = a.strip_prefix("--edition=") {
            r.unit.edition = e.parse().unwrap();
        } else if a.ends_with(".rs") && (!args[k - 1].starts_with("--") || args[k - 1].contains('=')) {
            r.unit.root = Path::new(args[0]).join(a);
            r.base = (!a.starts_with('/') && std::env::var_os("FTL_STRICT").is_some()).then(|| args[0].into());
        }
        match *a {
            "--crate-name" => r.unit.name = next.into(),
            "--cfg" => r.unit.cfg.push(cfg(next)),
            "--test" => {
                r.unit.test = true;
                r.unit.cfg.push(("test".into(), None));
            }
            "-C" if next == "debug-assertions=on" => r.unit.cfg.push(("debug_assertions".into(), None)),
            "-C" if next == "overflow-checks=on" => r.unit.overflow_checks = true,
            "--crate-type" if next == "proc-macro" => r.unit.makes_macros = true,
            "--proc-macro" => r.unit.server = Some(next.into()),
            "-C" if next.starts_with("extra-filename=") => r.hash = next["extra-filename=".len()..].into(),
            "-C" if next.starts_with("panic=") => r.panic = next["panic=".len()..].into(),
            "--extern" => {
                if let Some((n, p)) = next.split_once('=') {
                    let stem = Path::new(p).file_stem().unwrap().to_str().unwrap();
                    r.externs.push((n.rsplit(':').next().unwrap().into(), stem[stem.rfind('-').unwrap_or(0)..].trim_start_matches("lib").into()));
                }
            }
            _ => {}
        }
    }
    // `std` has no hash in its file's name.
    if r.hash.is_empty() {
        r.hash = r.unit.name.clone();
    }
    let env = std::fs::read_to_string(p.with_extension("env")).unwrap_or_default();
    r.unit.dir = args[0].into();
    r.unit.env = env.lines().filter_map(|l| l.split_once('=')).map(|(a, b)| (a.into(), b.into())).collect();
    r
}

/// Whether the crate with this hash or name has overflow checks.
pub fn is_checked(records: &Path, krate: &str) -> bool {
    let files = std::fs::read_dir(records).into_iter().flatten().flatten().map(|e| e.path());
    files.filter(|p| p.to_string_lossy().ends_with(&format!("{krate}.args"))).any(|p| record(&p).unit.overflow_checks)
}

/// The recorded crates, dependencies first.
fn read(dir: &Path) -> Vec<Record> {
    let files = std::fs::read_dir(dir).into_iter().flatten().map(|e| e.unwrap().path());
    let mut left: Vec<_> = files.filter(|p| p.extension().is_some_and(|e| e == "args")).map(|p| record(&p)).collect();
    left.sort_by(|a, b| b.path.cmp(&a.path));
    let mut order: Vec<Record> = vec![];
    while !left.is_empty() {
        let ready = left.iter().position(|r| r.externs.iter().all(|e| !left.iter().any(|x| x.hash == e.1)));
        order.push(left.swap_remove(ready.expect("a cycle")));
    }
    order
}

/// What `rustc --print cfg` of the version that the library is from says about the target, without
/// `panic` and the checks. A stable rustc leaves out a part that the library needs.
const TARGET: &str = include_str!("target.txt");

/// The standard library in a session, and what is needed to load crates that use it.
pub struct Library {
    pub crates: Vec<Record>,
    /// The number of each crate by its hash.
    ids: HashMap<String, usize>,
    /// The crates that all others can use.
    pub given: Vec<(String, usize)>,
    pub target: Vec<(String, Option<String>)>,
    /// What most programs do not need: `test` and what it uses.
    rest: Vec<Record>,
    /// The number of all crates of the standard library that are there.
    pub own: Vec<usize>,
}

impl Library {
    /// `library` has the records of a build of the standard library.
    pub fn load(session: &mut Session, library: &Path, checked: bool) -> Library {
        session.checked = checked;
        let target: Vec<_> = TARGET.lines().map(cfg).collect();
        let std = read(library);
        // Only what `std` and `proc_macro` need.
        let mut needed: Vec<String> = std.iter().filter(|r| r.unit.name == "proc_macro").map(|r| r.hash.clone()).collect();
        let mut k = 0;
        while k < needed.len() {
            let r = std.iter().find(|r| r.hash == needed[k]).expect("a dependency that was not recorded");
            let more: Vec<String> = r.externs.iter().map(|e| e.1.clone()).filter(|h| !needed.contains(h)).collect();
            needed.extend(more);
            k += 1;
        }
        let (std, mut rest): (Vec<Record>, Vec<Record>) = std.into_iter().partition(|r| needed.contains(&r.hash));
        rest.retain(|r| ["test", "getopts"].contains(&r.unit.name.as_str()));
        let mut l = Library { crates: vec![], ids: HashMap::new(), given: vec![], target, rest, own: vec![] };
        for r in std {
            // For macros that its dependencies pass on.
            let lib = |n: &str| Some((n.to_string(), session.crates.iter().position(|c| c.unit.name == n)?));
            let more = ["core", "alloc"].into_iter().filter_map(lib).collect();
            l.add(session, r, more);
        }
        l.own = (0..session.crates.len()).collect();
        l.given = ["std", "core", "alloc", "proc_macro"].map(|n| (n.to_string(), session.crates.iter().position(|c| c.unit.name == n).unwrap())).to_vec();
        l
    }
    fn add(&mut self, session: &mut Session, r: Record, more: Vec<(String, usize)>) {
        let mut unit = r.unit.clone();
        unit.cfg.extend(self.target.iter().filter(|c| c.0 != "panic").cloned());
        unit.cfg.push(("panic".into(), Some(r.panic.clone())));
        unit.deps = r.externs.iter().filter_map(|(n, h)| Some((n.clone(), *self.ids.get(h)?))).collect();
        unit.deps.extend(more);
        if let Some(b) = r.base.clone() {
            session.base = Some(b);
        }
        self.ids.insert(r.hash.clone(), session.load(unit));
        self.crates.push(r);
    }
    /// The number of the crate that was compiled with `-C extra-filename=HASH`.
    pub fn of_hash(&self, hash: &str) -> Option<usize> {
        self.ids.get(hash).copied()
    }
    /// The crates that were compiled with `-C extra-filename=HASH`, with their numbers.
    pub fn hashes(&self) -> impl Iterator<Item = (&str, usize)> {
        self.ids.iter().map(|(h, &k)| (h.as_str(), k))
    }
    /// The crate `test`.
    pub fn test(&mut self, session: &mut Session) -> Option<usize> {
        for r in std::mem::take(&mut self.rest) {
            let more = self.given.clone();
            self.own.push(session.crates.len());
            self.add(session, r, more);
        }
        session.crates.iter().rposition(|c| c.unit.name == "test" && c.unit.env.iter().any(|e| e.0 == "CARGO_MANIFEST_DIR" && e.1.ends_with("library/test")))
    }
    /// The program that runs the macros of a crate. It has to use the same `proc_macro`.
    pub fn server(&mut self, session: &mut Session, krate: usize, root: &Path) -> Option<usize> {
        let deps = [self.given.clone(), vec![("proc_macro".into(), self.of_hash("-ftl")?), ("tested".into(), krate)]].concat();
        let deps = deps.into_iter().rev().collect();
        let cfg = session.crates[self.given[0].1].unit.cfg.clone();
        Some(session.load(Unit { name: "ftl_macros".into(), root: root.into(), edition: 2024, cfg, deps, ..Unit::default() }))
    }
    /// The program that runs the tests of a crate.
    pub fn harness(&mut self, session: &mut Session, krate: usize, root: &Path) -> Option<usize> {
        let test = self.test(session)?;
        let mut deps = self.given.clone();
        deps.extend([("test".into(), test), ("tested".into(), krate)]);
        let cfg = session.crates[self.given[0].1].unit.cfg.clone();
        Some(session.load(Unit { name: "ftl_harness".into(), root: root.into(), edition: 2024, cfg, deps, ..Unit::default() }))
    }
    /// The crates that this one can use without saying so to cargo: `test`, for its benchmarks, only if
    /// it is asked for.
    fn given_to(&mut self, session: &mut Session, root: &Path, of_tests: bool) -> Vec<(String, usize)> {
        let mut l = self.given.clone();
        if asks_for_test(root) || of_tests && root.parent().is_some_and(asks_for_test) {
            l.extend(self.test(session).map(|k| ("test".to_string(), k)));
        }
        l
    }
    /// Loads the crates of a build that are wanted, and gives the numbers of all of them.
    pub fn build(&mut self, session: &mut Session, records: &Path, wanted: impl Fn(&Record) -> bool) -> Vec<usize> {
        let mut all = vec![];
        for r in read(records) {
            let hash = r.hash.clone();
            if wanted(&r) || !self.ids.contains_key(&hash) {
                let more = self.given_to(session, &r.unit.root, r.unit.cfg.iter().any(|c| c.0 == "test"));
                self.add(session, r, more);
            }
            all.push(self.ids[&hash]);
        }
        all
    }
    /// Loads a program that is one file.
    pub fn file(&mut self, session: &mut Session, name: &str, root: &Path) -> usize {
        let cfg = &session.crates[self.given[0].1].unit.cfg;
        let cfg = cfg.iter().filter(|c| c.0.starts_with("target") || c.0 == "unix" || c.0 == "panic").cloned().collect();
        let deps = self.given_to(session, root, false);
        let edition = std::env::var("FTL_EDITION").ok().and_then(|e| e.parse().ok()).unwrap_or(2024);
        let overflow_checks = session.checked;
        session.load(Unit { name: name.into(), root: root.into(), edition, cfg, deps, overflow_checks, ..Unit::default() })
    }
}

/// Whether a file, or one in this directory, has `extern crate test;`.
fn asks_for_test(at: &Path) -> bool {
    match std::fs::read_dir(at) {
        Ok(l) => l.flatten().map(|e| e.path()).any(|p| (p.is_dir() || p.extension().is_some_and(|e| e == "rs")) && asks_for_test(&p)),
        Err(_) => std::fs::read_to_string(at).is_ok_and(|t| t.contains("extern crate test;")),
    }
}

pub fn load(library: &Path, records: &Path) -> Recorded {
    let start = Instant::now();
    let mut session = Session::default();
    let mut l = Library::load(&mut session, library, false);
    let (first, number) = (start.elapsed(), l.crates.len());
    l.build(&mut session, records, |_| true);
    Recorded { session, crates: l.crates, time: start.elapsed(), library: first, number }
}
