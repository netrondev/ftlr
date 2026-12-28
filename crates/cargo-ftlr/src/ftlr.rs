//! Compiles one program with all that it uses.
//!
//!     ftlr LIBRARY-RECORDS PROGRAM.rs OUTPUT.o
//!     ftlr LIBRARY-RECORDS BUILD-RECORDS CRATE OUTPUT.o
//!
//! The first run makes an image of the compiler's memory with the standard library in it, which
//! later runs start from. It is made again when the compiler or the records change. `FTL_IMAGE`
//! is where it is (`image` among the records of the library if not set), or `0` for none.
//!
//! `FTL_KEPT` is an image of an earlier build of the same program that `--keep` made, with everything but
//! the crates in `FTL_CHANGED` (their hashes, with commas between them). These are loaded again. As they
//! were they stay in that memory, too, but no other crate sees them. Whoever sets this knows that nothing
//! else changed.
//!
//! It stops with an error when it needs more than `FTL_MEMORY` GB, or, without that, when the system
//! has nearly no memory left.
//!
//! With `FTL_SHARED=1`, CRATE is a library for other languages, which has no `main`, and the names
//! that they can use are printed.
//!
//! With `FTL_CHECK=1`, CRATE may be a library: all of its functions are compiled that can be, and what
//! is wrong with the others is told.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ftl_alloc::image;
use ftl_expand::Session;
use ftl_expand::recorded::{Library, Record};
use ftl_lower::Low;
use ftl_resolve::{Resolver, To, VALUE};
use ftl_syntax::Kind;
use ftl_types::items::Cx;

#[global_allocator]
static ALLOC: ftl_alloc::Alloc = ftl_alloc::Alloc;

/// Uses what most programs use, so that it is ready in the image.
const COMMON: &str = include_str!("common.rs");

fn main() {
    ftl_alloc::limit(std::env::var("FTL_MEMORY").ok().and_then(|n| n.parse::<usize>().ok()).map(|gb| gb << 30));
    ftl_lower::answer_questions();
    std::thread::Builder::new().stack_size(1 << 28).spawn(run).unwrap().join().unwrap();
}

/// The compiler after the standard library.
struct State {
    session: *mut Session,
    library: Library,
    /// `None` only while the session changes.
    low: Option<Low<'static>>,
}

/// What `#[global_allocator]` stands for.
const ALLOCATOR: &str = "\
use std::alloc::{GlobalAlloc, Layout};
#[no_mangle]
unsafe fn __rg_alloc(size: usize, align: usize) -> *mut u8 {
    unsafe { GlobalAlloc::alloc(&tested::OWNER, Layout::from_size_align_unchecked(size, align)) }
}
#[no_mangle]
unsafe fn __rg_dealloc(p: *mut u8, size: usize, align: usize) {
    unsafe { GlobalAlloc::dealloc(&tested::OWNER, p, Layout::from_size_align_unchecked(size, align)) }
}
#[no_mangle]
unsafe fn __rg_realloc(p: *mut u8, size: usize, align: usize, new: usize) -> *mut u8 {
    unsafe { GlobalAlloc::realloc(&tested::OWNER, p, Layout::from_size_align_unchecked(size, align), new) }
}
#[no_mangle]
unsafe fn __rg_alloc_zeroed(size: usize, align: usize) -> *mut u8 {
    unsafe { GlobalAlloc::alloc_zeroed(&tested::OWNER, Layout::from_size_align_unchecked(size, align)) }
}
";

impl State {
    fn new(records: &Path) -> State {
        let mut session = Session::default();
        let library = Library::load(&mut session, records);
        State { session: Box::into_raw(Box::new(session)), library, low: None }
    }
    /// Loads more crates.
    fn load(&mut self, f: impl FnOnce(&mut Library, &mut Session)) {
        if let Some(l) = &mut self.low {
            l.c.r.s = Box::leak(Box::default());
        }
        // SAFETY: made by `Box::into_raw`. Only the resolver keeps a reference, and it has another
        // session now.
        f(&mut self.library, unsafe { &mut *self.session });
    }
    /// Takes in the crates that were loaded.
    fn resolve(&mut self) -> &mut Low<'static> {
        // SAFETY: as above; the next change is in `load`, after this reference is gone.
        let s: &'static Session = unsafe { &*self.session };
        let old = self.low.take();
        let mut r = match &old {
            Some(_) => None,
            None => Some(Resolver::new(s)),
        };
        let low = match old {
            Some(mut l) => {
                let from = l.c.r.roots.len();
                l.c.r.s = s;
                l.c.r.extend();
                (from..s.crates.len()).for_each(|k| l.c.r.resolve_crate(k));
                l.c.extend();
                l.extend();
                l
            }
            None => {
                let mut r = r.take().unwrap();
                (0..s.crates.len()).for_each(|k| r.resolve_crate(k));
                Low::new(Cx::new(r))
            }
        };
        self.low.insert(low)
    }
    fn main_of(&mut self, krate: u32) -> Option<u32> {
        let r = &mut self.low.as_mut()?.c.r;
        // Also of `use app::run as main;`.
        let scope = r.defs[r.roots[krate as usize] as usize].scope;
        match r.member(scope, r.s.names.find(b"main")?, VALUE, 0).to() {
            To::Def(d) if r.defs[d as usize].kind == Kind::Fn => Some(d),
            _ => None,
        }
    }
}

/// A name that may be a keyword, as code can write it.
fn raw(name: &str) -> String {
    if name.starts_with("r#") { name.into() } else { format!("r#{name}") }
}

impl State {
    /// Loads a program that uses the crate which was wanted, and gives its `main`.
    fn more(&mut self, f: impl FnOnce(&mut Library, &mut Session) -> Option<usize>) -> Option<u32> {
        let mut number = None;
        let known = self.low.as_ref().map_or((0, 0), |l| (l.c.r.errors.len(), l.c.r.s.errors.len()));
        self.load(|l, s| number = f(l, s));
        let r = &self.resolve().c.r;
        for e in r.s.errors[known.1..].iter().chain(&r.errors[known.0..]) {
            eprintln!("error: {e:?}");
        }
        number.and_then(|n| self.main_of(n as u32))
    }
    /// The function that a program starts with. For tests that is one which runs them.
    fn entry(&mut self, krate: usize, output: &Path) -> Option<u32> {
        // SAFETY: nothing changes the session now.
        if !unsafe { &*self.session }.crates[krate].unit.test {
            return self.main_of(krate as u32);
        }
        let source = output.with_extension("harness.rs");
        std::fs::write(&source, self.harness(krate as u32)).unwrap();
        self.more(|l, s| l.harness(s, krate, &source))
    }
    /// The same for a crate with macros: another program asks this one to run them, which it declares in a file.
    fn server(&mut self, krate: usize, output: &Path) -> Option<u32> {
        let (mut declared, mut table) = (String::new(), String::new());
        // SAFETY: as above.
        for (k, m) in unsafe { &*self.session }.procedural_functions(krate).into_iter().enumerate() {
            let (sort, name, function) = (m.sort, m.name, m.function);
            let helpers: String = m.helpers.iter().map(|h| format!(", {h}")).collect();
            declared += &format!("#[ftl_proc({sort}, {k}{helpers})]\n#[macro_export]\nmacro_rules! {name} {{ () => {{}} }}\n");
            let of = sort[..1].to_uppercase() + &sort[1..];
            table += &format!("        ({name:?}, proc_macro::Macro::{of}(tested::{})),\n", raw(&function));
        }
        std::fs::write(output.with_extension("declared.rs"), declared).unwrap();
        let source = output.with_extension("harness.rs");
        std::fs::write(&source, format!("fn main() {{\n    proc_macro::serve(&[\n{table}    ]);\n}}\n")).unwrap();
        self.more(|l, s| l.server(s, krate, &source))
    }
    /// The crate and the path of the `#[global_allocator]` of a program.
    fn allocator(&self, krate: usize) -> Option<(usize, String)> {
        let low = self.low.as_ref()?;
        let r = &low.c.r;
        // The crates of the library come first.
        let first = r.s.crates.iter().position(|c| c.unit.name == "std").map_or(0, |k| k + 1);
        let from = *r.roots.get(first)?;
        let d = (from..r.defs.len() as u32).find(|&d| {
            let def = r.defs[d as usize];
            def.kind == Kind::Static && def.attrs != 0 && low.attribute(d, "global_allocator").is_some() && low.c.reaches(krate, def.krate as usize)
        })?;
        let (mut path, mut at) = (vec![], d);
        while r.defs[at as usize].kind != Kind::File {
            path.push(raw(r.s.names.get(r.defs[at as usize].name)));
            at = r.defs[at as usize].parent;
        }
        path.reverse();
        Some((r.defs[d as usize].krate as usize, path.join("::")))
    }
    /// The source of a program that runs the tests of a crate. No name in it is private to the resolver.
    fn harness(&self, krate: u32) -> String {
        let low = self.low.as_ref().unwrap();
        let r = &low.c.r;
        let mut all = vec![];
        for d in r.roots[krate as usize]..r.defs.len() as u32 {
            let def = r.defs[d as usize];
            if def.krate != krate || def.kind != Kind::Fn || !r.s.tests.contains(&(def.ast, def.node)) {
                continue;
            }
            // Those inside of functions cannot be named.
            let (mut path, mut at) = (vec![], d);
            while r.defs[at as usize].kind != Kind::File {
                if at != d && r.defs[at as usize].kind != Kind::Mod {
                    path.clear();
                    break;
                }
                path.push(r.s.names.get(r.defs[at as usize].name));
                at = r.defs[at as usize].parent;
            }
            if path.is_empty() {
                continue;
            }
            path.reverse();
            all.push((path, d));
        }
        all.sort();
        let abort = if r.s.crates[krate as usize].unit.cfg.contains(&("panic".into(), Some("abort".into()))) { "_abort" } else { "" };
        let mut s = format!(
            "extern crate test;\n// Without a test, nothing else would name the crate, and its impls would not be there.\nextern crate tested as _;\nfn main() -> std::process::ExitCode {{\n    test::test_main_env_args{abort}(&[\n"
        );
        for (path, d) in all {
            let call = path.iter().map(|n| raw(n)).collect::<Vec<_>>().join("::");
            let at = r.s.locate(r.ast(r.defs[d as usize].ast).tokens.start[r.ast(r.defs[d as usize].ast).nodes[r.defs[d as usize].node as usize].tok as usize]);
            let (file, line) = at.rsplit_once(':').unwrap_or((&at, "0"));
            let ignore = low.attribute(d, "ignore");
            let message = ignore.as_ref().filter(|m| !m.is_empty()).map_or("None".into(), |m| format!("Some({m:?})"));
            let panics = match low.attribute_text(d, "should_panic") {
                None => "No".into(),
                Some(t) => match t.split_once('=') {
                    Some((_, m)) => {
                        let text = ftl_types::format::unescape(m.trim().trim_end_matches([')', ' ', ',', '\n']));
                        format!("YesWithMessage({:?})", String::from_utf8_lossy(&text))
                    }
                    None => "Yes".into(),
                },
            };
            let run = if low.attribute(d, "bench").is_some() {
                format!("test::StaticBenchFn(|b| test::assert_test_result(tested::{call}(b)))")
            } else {
                format!("test::StaticTestFn(|| test::assert_test_result(tested::{call}()))")
            };
            s += &format!(
                "        &test::TestDescAndFn {{ desc: test::TestDesc {{ name: test::StaticTestName({:?}), ignore: {}, ignore_message: {message}, source_file: {file:?}, start_line: {line}, start_col: 0, end_line: {line}, end_col: 0, should_panic: test::ShouldPanic::{panics}, compile_fail: false, no_run: false, test_type: test::TestType::UnitTest }}, testfn: {run} }},\n",
                path.join("::"),
                ignore.is_some()
            );
        }
        s + "    ])\n}\n"
    }
}

/// Tells apart what an image can be of.
fn id(records: &Path, more: u64) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    more.hash(&mut h);
    let mut add = |p: &Path| {
        if let Ok(m) = std::fs::metadata(p) {
            (p, m.len(), m.modified().ok()).hash(&mut h);
        }
    };
    add(&std::env::current_exe().unwrap_or_default());
    let mut all: Vec<PathBuf> = std::fs::read_dir(records).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.retain(|p| p.extension().is_some_and(|e| e == "args" || e == "env"));
    all.sort();
    all.iter().for_each(|p| add(p));
    h.finish()
}

fn make_image(records: &Path, file: &Path, id: u64) {
    let source = file.with_extension("common.rs");
    std::fs::write(&source, COMMON).unwrap();
    // SAFETY: what this thread has from before lives until the process ends.
    if !unsafe { image::begin() } {
        return eprintln!("the memory for the library image is taken");
    }
    let mut state = Box::new(State::new(records));
    let mut krate = 0;
    state.load(|l, s| krate = l.file(s, "ftl_common", &source));
    state.resolve();
    let main = state.main_of(krate as u32).unwrap();
    let low = state.low.as_mut().unwrap();
    // The types in all bodies of the library, as rustc has them in its metadata.
    for d in 1..low.c.r.defs.len() as u32 {
        if low.has_body(d) {
            low.c.tree(d);
        }
    }
    low.program(Some(main));
    low.prepare();
    low.problems.clear();
    low.reserve();
    state.load(|_, s| s.reserve());
    state.resolve();
    if let Err(e) = image::save(file, id, Box::into_raw(state) as *mut u8) {
        eprintln!("the library image cannot be written: {e}");
    }
}

/// Compiles a program once more, in a process that then writes its memory to a file, for builds in which
/// only some crates change: `ftlr LIBRARY --keep LIBRARY-IMAGE BUILD-RECORDS CRATE CHANGED IMAGE`
fn keep(library: &Path, args: &[String]) {
    let [common, build, krate, changed, file] = args else { panic!("five arguments") };
    let (build, file) = (Path::new(build), Path::new(file));
    let refuse = |why: &str| -> ! {
        eprintln!("this build is not kept: {why}");
        std::process::exit(2)
    };
    let changes = |r: &Record| changed.split(',').any(|c| r.hash == c);
    // SAFETY: as in `run`.
    let Some(p) = (unsafe { image::load(Path::new(common), id(library, 0)) }) else { refuse("the image of the library cannot be used") };
    // From here on, all that is allocated is in the image.
    let mut state = unsafe { Box::from_raw(p as *mut State) };
    // SAFETY: nothing changes the session while this is used.
    let crates = |state: &State| unsafe { &*state.session }.crates.len() as u32;
    let first = crates(&state);
    state.load(|l, s| l.build(s, build, |r| !changes(r)));
    let exported = state.resolve().exported().clone();
    let from = crates(&state);
    let mut number = 0;
    state.load(|l, s| {
        l.build(s, build, changes);
        number = l.of_hash(krate).expect("the program is among those that change");
    });
    // Others may use what they give a name to, and would go on to use what it was.
    if state.resolve().exported().iter().any(|e| exported.get(e.0) != Some(e.1)) {
        refuse("a crate that changes defines functions for others by their names");
    }
    let Some(main) = state.entry(number, &file.with_extension("o")) else { refuse("it has no `main`") };
    // With what runs its tests.
    let to = crates(&state);
    let low = state.low.as_mut().unwrap();
    low.c.i.krate = low.c.r.defs[main as usize].krate;
    low.program_to_keep(main);
    if !low.problems.is_empty() {
        refuse("it has mistakes");
    }
    low.prepare();
    low.go_on_without(first, from..to);
    *low.exported() = exported;
    low.reserve();
    state.load(|_, s| s.reserve());
    state.resolve();
    if let Err(e) = image::save(file, id(library, 0), Box::into_raw(state) as *mut u8) {
        refuse(&e.to_string());
    }
}

/// A line for each file and variable that may be different the next time, with the hash of the crate that uses it.
fn what_was_read(library: &Library, s: &Session) -> String {
    let crates: std::collections::HashMap<usize, &str> = library.hashes().map(|(h, k)| (k, h)).collect();
    let is_fixed = |p: &str| ["/registry/src/", "/git/checkouts/", "/rust-src/", "/rustlib/src/"].iter().any(|d| p.contains(d));
    let mut out = String::new();
    for (k, p) in s.read.borrow().iter() {
        let path = p.display().to_string();
        // Without the crates that others took the place of.
        if let Some(h) = crates.get(k)
            && !is_fixed(&path)
        {
            out += &format!("read {h} {path}\n");
        }
    }
    for (k, name) in s.asked.borrow().iter() {
        if let Some(h) = crates.get(k) {
            out += &format!("asked {h} {name}\n");
        }
    }
    out
}

/// Ends with the errors in a crate, or the first of them if there are many.
fn give_up(name: &str, errors: &[String]) -> ! {
    const SHOWN: usize = 20;
    for e in errors.iter().take(SHOWN) {
        eprintln!("error: {e}");
    }
    if errors.len() > SHOWN {
        eprintln!("error: .. and {} more", errors.len() - SHOWN);
    }
    eprintln!("error: ftlr cannot compile `{name}`; `cargo check` tells whether the mistake is in the program or in ftlr");
    std::process::exit(1)
}

fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let records = Path::new(&args[0]);
    if args[1] == "--image" {
        return make_image(records, Path::new(&args[2]), id(records, 0));
    }
    if args[1] == "--keep" {
        return keep(records, &args[2..]);
    }
    // For `cargo-ftlr`: what is not right is an error, told where people see it.
    let strict = std::env::var_os("FTL_STRICT").is_some();
    let start = Instant::now();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    let given = std::env::var("FTL_IMAGE").unwrap_or_default();
    let common = if given.is_empty() { records.join("image") } else { PathBuf::from(&given) };
    let file = args[1].ends_with(".rs");
    let mut state = None;
    // SAFETY: `id` is that of this executable, whose images have a `State`.
    let load = |p: &Path, id: u64| unsafe { image::load(p, id).map(|p| Box::from_raw(p as *mut State)) };
    let own = std::env::var_os("FTL_KEPT").map(PathBuf::from).unwrap_or_default();
    let changed = std::env::var("FTL_CHANGED").unwrap_or_default();
    if !own.as_os_str().is_empty() {
        state = load(&own, id(records, 0));
    }
    let kept = state.is_some();
    if given != "0" && !kept {
        let id = id(records, 0);
        state = load(&common, id);
        // One makes it while the others wait.
        let lock = if state.is_none() { std::fs::File::create(format!("{}.lock", common.display())).ok().filter(|f| f.lock().is_ok()) } else { None };
        if lock.is_some() {
            state = load(&common, id);
        }
        if state.is_none() {
            let t = Instant::now();
            // In another process, because this one has memory of its own already.
            let _ = std::process::Command::new(std::env::current_exe().unwrap()).args([&args[0], "--image"]).arg(&common).status();
            println!("the library image took {:.0} ms", ms(t));
            state = load(&common, id);
        }
    }
    let from = if state.is_none() {
        None
    } else if kept {
        Some((own.clone(), id(records, 0)))
    } else {
        Some((common.clone(), id(records, 0)))
    };
    let mut state = state.unwrap_or_else(|| Box::new(State::new(records)));
    let mapped = ms(start);
    // Its buffer is used until the end.
    let _ = std::io::stdout();
    let mark = ftl_alloc::mark();
    let mut krate = 0;
    state.load(|l, s| {
        if file {
            let path = Path::new(&args[1]);
            // As rustc does it without `--crate-name`.
            let name = path.file_stem().map_or("main".into(), |n| n.to_string_lossy().replace('-', "_"));
            krate = l.file(s, &name, path);
        } else {
            l.build(s, Path::new(&args[1]), |r| !kept || changed.split(',').any(|c| r.hash == c));
            krate = l.of_hash(&args[2]).or_else(|| s.crates.iter().rposition(|c| c.unit.name == args[2])).unwrap();
        }
    });
    if std::env::var_os("FTL_MACROS").is_some() {
        // SAFETY: nothing changes the session now.
        for m in unsafe { &*state.session }.procedural_functions(krate) {
            println!("macro {} {} {}", m.sort, m.name, m.function);
        }
        std::process::exit(0);
    }
    let loaded = ms(start);
    let r = &state.resolve().c.r;
    let name = r.s.crates[krate].unit.name.clone();
    if strict {
        // What follows from these would only hide them.
        let all: Vec<String> = r.s.errors.iter().chain(&r.errors).map(|e| e.to_string()).collect();
        if !all.is_empty() {
            give_up(&name, &all);
        }
    }
    for e in r.s.errors.iter().chain(&r.errors) {
        println!("error: {e:?}");
    }
    let resolved = ms(start);
    let is_shared = std::env::var_os("FTL_SHARED").is_some();
    // Such a program has a function for C with that name.
    // SAFETY: nothing changes the session now.
    let no_main = is_shared || unsafe { &*state.session }.has_attribute(krate, "no_main");
    let output = Path::new(args.last().unwrap());
    // SAFETY: as above.
    let (makes_macros, is_test) = {
        let u = unsafe { &(&(*state.session).crates)[krate].unit };
        (u.makes_macros, u.test)
    };
    let main = if no_main && !is_test {
        None
    } else if makes_macros && !is_test && strict {
        state.server(krate, output)
    } else {
        state.entry(krate, output)
    };
    if let Some((k, path)) = state.allocator(krate) {
        let source = output.with_extension("allocator.rs");
        std::fs::write(&source, ALLOCATOR.replace("OWNER", &path)).unwrap();
        state.more(|l, s| l.harness(s, k, &source));
    }
    let check = std::env::var_os("FTL_CHECK").is_some();
    if main.is_none() && !check && !no_main {
        if strict {
            eprintln!("error: there is no `main` function")
        } else {
            println!("error: there is no `main`")
        }
        std::process::exit(1);
    }
    let low = state.low.as_mut().unwrap();
    if let Some(main) = main {
        // The crate that came last may be the one with the allocator, which does not see all others.
        low.c.i.krate = low.c.r.defs[main as usize].krate;
    } else if no_main {
        low.c.i.krate = krate as u32;
    }
    low.unwinds = !low.c.r.s.crates[krate].unit.cfg.contains(&("panic".into(), Some("abort".into())));
    let full = std::env::var_os("FTL_NOOPT").is_none() && std::env::var_os("FTL_QUICK").is_none();
    if !full {
        low.ready.clear();
    }
    let seen = match main {
        _ if !check => low.program(main),
        _ => low.library(krate as u32),
    };
    if std::env::var_os("FTL_PROGRESS").is_some() {
        let mut all = low.weights();
        low.counts();
        all.sort_by_key(|x| std::cmp::Reverse(x.1));
        all.iter().filter(|x| x.1 >> 20 > 0).for_each(|(what, n)| eprintln!("{:6} MB {what}", n >> 20));
        eprintln!(
            "{:6} MB in all of {}, an expression has {} bytes",
            all.iter().map(|x| x.1).sum::<usize>() >> 20,
            ftl_alloc::resident() >> 20,
            size_of::<ftl_types::tree::Expr>()
        );
    }
    let assembly = low.assembly(&seen);
    let (mut m, done) = low.finish(&seen);
    let code = if full { std::mem::take(&mut low.code) } else { vec![] };
    let problems = std::mem::take(&mut low.problems);
    let names = low.names();
    let exports = if is_shared { std::mem::take(&mut low.exports) } else { vec![] };
    let mut links: Vec<String> = low.c.r.s.crates.iter().flat_map(|c| c.links.clone()).collect();
    // A crate's own come before those of the crates that it uses.
    let mut seen = std::collections::HashSet::new();
    links.retain(|l| seen.insert(l.clone()));
    links.reverse();
    let read = if strict { what_was_read(&state.library, unsafe { &*state.session }) } else { String::new() };
    // The process ends soon, and gives everything back at once.
    let (low, session) = (&raw mut *low, state.session);
    std::mem::forget(state);
    let lowered = ms(start);
    if strict && !problems.is_empty() {
        // An unknown type is what an earlier error left behind, also in the functions of the standard library.
        let library = records.join("").display().to_string();
        let follows = |p: &String| {
            p.split(|c: char| c != '_' && !c.is_alphanumeric()).any(|w| matches!(w, "ERROR" | "VAR")) || p.contains("/rust-src/") || p.starts_with(&library)
        };
        let (after, first): (Vec<String>, Vec<String>) = problems.iter().map(|p| p.0.to_string()).partition(follows);
        give_up(&name, if first.is_empty() { &after } else { &first });
    }
    for (p, n) in &problems {
        println!("{n:6} {p}");
    }
    print!("{read}");
    if strict && check {
        std::process::exit(0);
    }
    let functions = m.syms.iter().filter(|s| s.def.is_function()).count();
    let (mut done, mut code, mut assembly, mut names, mut for_linker) = (done, code, assembly, names, (exports, links));
    let ready = done.iter().flatten().count();
    if functions - ready.min(functions) > ftl_lower::MANY || std::env::var_os("FTL_PACK").is_some() {
        // What needs the most goes first, so that there is room for the copies.
        // SAFETY: nothing uses the session or what was made with it any more.
        unsafe {
            (*low).give_back();
            (*session).text = String::new();
        }
        // SAFETY: of what was made since the mark, only these six are used from here on, and the
        // copies have all of their parts. The names that a build is known by are older.
        (m, done, code, assembly, names, for_linker) = unsafe {
            mark.release(|| {
                let new = (m.clone(), done.clone(), code.clone(), assembly.clone(), names.clone(), for_linker.clone());
                std::mem::forget((m, done, code, assembly, names, for_linker, problems));
                new
            })
        };
    }
    if std::env::var_os("FTL_VERIFY").is_some() {
        for s in &m.syms {
            let r = match &s.def {
                ftl_ir::Def::Func(f) => ftl_ir::verify(f),
                ftl_ir::Def::Packed(p) => ftl_ir::verify(&p.unpack()),
                _ => Ok(()),
            };
            if let Err(e) = r {
                println!("{}: {e}", s.name);
            }
        }
    }
    let dump = |m: &ftl_ir::Module, var: &str| {
        let Ok(name) = std::env::var(var) else { return };
        for (k, s) in m.syms.iter().enumerate() {
            if s.name.starts_with(&name) {
                match &s.def {
                    ftl_ir::Def::Func(f) => println!("@{k} {}:\n{f}", s.name),
                    ftl_ir::Def::Packed(p) => println!("@{k} {}:\n{}", s.name, p.unpack()),
                    d => println!("@{k} {}: {d:?}", s.name),
                }
            }
        }
    };
    dump(&m, "FTL_DUMP");
    if std::env::var_os("FTL_NOOPT").is_none() {
        ftl_opt::optimize_rest(&mut m, if full { ftl_opt::Level::Full } else { ftl_opt::Level::Quick }, &done);
    }
    dump(&m, "FTL_DUMP_OPT");
    let optimized = ms(start);
    let file = std::fs::File::create(output).map_err(|e| e.to_string());
    if let Err(e) = file.and_then(|f| ftl_x64::write_program(&m, &code, &names, f)) {
        eprintln!("error: {}: {e}", output.display());
        std::process::exit(1);
    }
    if !assembly.is_empty()
        && let Err(e) = add_assembly(output, &assembly)
    {
        eprintln!("error: {e}");
        let _ = std::fs::remove_file(output);
        std::process::exit(1);
    }
    let (exports, links) = for_linker;
    exports.iter().for_each(|e| println!("export {e}"));
    links.iter().for_each(|l| println!("link {l}"));
    if kept {
        println!("kept");
    }
    println!(
        "library {mapped:.0} ms, loading {:.0} ms, resolving {:.0} ms, bodies {:.0} ms, optimizing {:.0} ms, code {:.0} ms; {functions} functions, {ready} of them ready",
        loaded - mapped,
        resolved - loaded,
        lowered - resolved,
        optimized - lowered,
        ms(start) - optimized
    );
    std::mem::forget((m, code));
    if let Some((p, id)) = from
        && let Err(e) = image::learn(&p, id)
    {
        eprintln!("what the image needs cannot be noted: {e}");
    }
}

/// Assembler code without `// ..`, which only the assembler of LLVM takes for a comment.
fn without_comments(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("//") {
        return text.into();
    }
    let line = |l: &str| {
        let (mut quoted, mut k) = (false, 0);
        let b = l.as_bytes();
        while k < b.len() {
            match b[k] {
                b'"' => quoted = !quoted,
                b'\\' if quoted => k += 1,
                b'/' if !quoted && b.get(k + 1) == Some(&b'/') => return format!("{}\n", &l[..k]),
                _ => {}
            }
            k += 1;
        }
        format!("{l}\n")
    };
    text.lines().map(line).collect::<String>().into()
}

/// Lets the system's assembler translate what `asm!` needs it for, and puts that into the object.
fn add_assembly(object: &Path, text: &str) -> Result<(), String> {
    let cc = std::env::var_os("CC").unwrap_or_else(|| "cc".into());
    let [source, other, whole] = ["asm.s", "asm.o", "whole.o"].map(|e| object.with_extension(e));
    std::fs::write(&source, &*without_comments(text)).map_err(|e| format!("{}: {e}", source.display()))?;
    let run = |args: &[&std::ffi::OsStr]| {
        let r = std::process::Command::new(&cc).args(args).output().map_err(|e| format!("{} cannot be started: {e}", cc.display()))?;
        if r.status.success() { Ok(()) } else { Err(format!("the assembler refuses the code of an `asm!`:\n{}", String::from_utf8_lossy(&r.stderr))) }
    };
    run(&["-c".as_ref(), "-o".as_ref(), other.as_os_str(), source.as_os_str()])?;
    run(&["-r".as_ref(), "-nostdlib".as_ref(), "-o".as_ref(), whole.as_os_str(), object.as_os_str(), other.as_os_str()])?;
    std::fs::rename(&whole, object).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&other);
    if std::env::var_os("FTL_ASM").is_none() {
        let _ = std::fs::remove_file(&source);
    }
    Ok(())
}
