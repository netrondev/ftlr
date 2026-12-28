//! Compiles one program with all that it uses.
//!
//!     ftlr LIBRARY-RECORDS PROGRAM.rs OUTPUT.o
//!     ftlr LIBRARY-RECORDS BUILD-RECORDS CRATE OUTPUT.o
//!
//! The first run makes an image of the compiler's memory with the standard library in it, which
//! later runs start from. It is made again when the compiler or the records change. `FTL_IMAGE`
//! is where it is (`image` among the records of the library if not set), or `0` for none. Programs with
//! overflow checks have another one, with `-checked` after its name; `FTL_CHECKED=1` is for PROGRAM.rs.
//!
//! `FTL_KEEP` is where the build writes an image of its own memory, for later ones to go on from: a copy of the
//! process does that while the rest of the build goes on. It holds `FTL_KEEP` with `.lock` after it for as long.
//!
//! `FTL_KEPT` is such an image. The crates in `FTL_CHANGED` (their hashes, with commas between them) are
//! loaded again, and those that it does not have. As they were they stay in that memory, too, but no other
//! crate sees them. Whoever sets this knows that nothing else changed.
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
use ftl_expand::recorded::{Library, is_checked};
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
    fn new(records: &Path, checked: bool) -> State {
        let mut session = Session::default();
        let library = Library::load(&mut session, records, checked);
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

/// The library image for programs with overflow checks is another one.
fn image_for(common: &Path, checked: bool) -> PathBuf {
    if checked { PathBuf::from(format!("{}-checked", common.display())) } else { common.into() }
}

fn make_image(records: &Path, file: &Path, checked: bool) {
    let source = file.with_extension("common.rs");
    std::fs::write(&source, COMMON).unwrap();
    // SAFETY: what this thread has from before lives until the process ends.
    if !unsafe { image::begin() } {
        return eprintln!("the memory for the library image is taken");
    }
    let mut state = Box::new(State::new(records, checked));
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
    low.reserve(8, 1);
    state.load(|_, s| s.reserve(1));
    state.resolve();
    if let Err(e) = image::save(file, id(records, checked as u64), Box::into_raw(state) as *mut u8) {
        eprintln!("the library image cannot be written: {e}");
    }
}

unsafe extern "C" {
    fn fork() -> i32;
    fn setsid() -> i32;
    fn dup2(from: i32, to: i32) -> i32;
    fn nice(more: i32) -> i32;
    fn _exit(code: i32) -> !;
}

/// Where the image of this build goes, if it can have one: the file, and one that is locked while it is written.
fn place_to_keep() -> Option<(PathBuf, std::fs::File)> {
    let file = PathBuf::from(std::env::var_os("FTL_KEEP")?);
    let lock = std::fs::File::create(file.with_extension("lock")).ok()?;
    lock.try_lock().ok()?;
    Some((file, lock))
}

/// Whether there is memory for all of a program at once. Without that, what is not needed any more is given
/// back on the way, and nothing is left to be kept.
fn may_stay() -> bool {
    /// How much is needed for each byte so far, in halves.
    const MORE: usize = 3;
    let (now, given) = (ftl_alloc::resident(), std::env::var("FTL_MEMORY").ok().and_then(|n| n.parse::<usize>().ok()));
    match given {
        Some(gb) => now / 2 * MORE < gb << 30,
        None => ftl_alloc::available().is_none_or(|free| now / 2 * (MORE - 2) + (1 << 30) < free),
    }
}

/// A file that belongs to an image, or to the object of a program.
fn beside(p: &Path, ending: &str) -> PathBuf {
    let mut name = p.as_os_str().to_owned();
    name.push(ending);
    name.into()
}
/// The objects that an image refers to, which are linked with whatever is built from it.
fn objects(image: &Path, many: usize) -> Vec<PathBuf> {
    let all = (0..many).flat_map(|k| [".o", ".asm.o"].map(|e| beside(image, &format!(".{k}{e}"))));
    all.enumerate().filter(|(k, p)| k % 2 == 0 || p.exists()).map(|(_, p)| p).collect()
}

/// What the process that writes an image has to know.
struct Stays {
    image: PathBuf,
    id: u64,
    aside: ftl_lower::Aside,
    /// The name of the object with what is new, and where that is in it.
    object: String,
    places: Vec<(u32, ftl_x64::Place)>,
}

/// Splits off a process that writes an image of all this to a file. Nobody waits for it.
fn keep(state: &mut Box<State>, stays: &mut Option<Stays>) {
    // SAFETY: this process has no other threads now, so that nothing is in the middle of something.
    if unsafe { fork() } != 0 {
        return;
    }
    // Cargo waits until nobody has its pipes any more, and Ctrl-C is not meant for this.
    if let Ok(none) = std::fs::File::options().read(true).write(true).open("/dev/null") {
        // SAFETY: only change what this process has open, and its place among others.
        unsafe {
            (0..3).for_each(|k| _ = dup2(std::os::fd::AsRawFd::as_raw_fd(&none), k));
            setsid();
            nice(10);
        }
    }
    let low = state.low.as_mut().unwrap();
    let Stays { image, id, aside, object, places } = stays.take().unwrap();
    low.stay(aside, Some(object), &places);
    low.reserve(0, 4);
    state.load(|_, s| s.reserve(4));
    let low = state.low.as_mut().unwrap();
    // SAFETY: as in `resolve`.
    low.c.r.s = unsafe { &*state.session };
    // The memory that this has belongs to the image.
    let done = image::save(&image, id, &raw mut **state as *mut u8).is_ok();
    // SAFETY: ends this process without anything that the other one still has to do.
    unsafe { _exit(if done { 0 } else { 1 }) }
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
    eprintln!("note: if `cargo check` finds nothing wrong with `{name}`, this is a mistake in ftlr");
    std::process::exit(1)
}

fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let records = Path::new(&args[0]);
    if args[1] == "--image" {
        return make_image(records, Path::new(&args[2]), args.len() > 3);
    }
    // For `cargo-ftlr`: what is not right is an error, told where people see it.
    let strict = std::env::var_os("FTL_STRICT").is_some();
    let start = Instant::now();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    let given = std::env::var("FTL_IMAGE").unwrap_or_default();
    let file = args[1].ends_with(".rs");
    let checked = if file { std::env::var_os("FTL_CHECKED").is_some() } else { is_checked(Path::new(&args[1]), &args[2]) };
    let common = image_for(&if given.is_empty() { records.join("image") } else { PathBuf::from(&given) }, checked);
    let id = id(records, checked as u64);
    let mut state = None;
    // SAFETY: `id` is that of this executable, whose images have a `State`.
    let load = |p: &Path, id: u64| unsafe { image::load(p, id, Some(&common)).map(|p| Box::from_raw(p as *mut State)) };
    let own = std::env::var_os("FTL_KEPT").map(PathBuf::from).unwrap_or_default();
    let changed = std::env::var("FTL_CHANGED").unwrap_or_default();
    if !own.as_os_str().is_empty() {
        state = load(&own, id);
    }
    let kept = state.is_some();
    if given != "0" && !kept {
        state = load(&common, id);
        // One makes it while the others wait.
        let lock = if state.is_none() { std::fs::File::create(format!("{}.lock", common.display())).ok().filter(|f| f.lock().is_ok()) } else { None };
        if lock.is_some() {
            state = load(&common, id);
        }
        if state.is_none() {
            let t = Instant::now();
            // In another process, because this one has memory of its own already.
            let _ = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&args[0], "--image"])
                .arg(&common)
                .args(checked.then_some("checked"))
                .status();
            println!("the library image took {:.0} ms", ms(t));
            state = load(&common, id);
        }
    }
    let from = if state.is_none() {
        None
    } else if kept {
        Some((own.clone(), id))
    } else {
        Some((common.clone(), id))
    };
    let mut state = state.unwrap_or_else(|| Box::new(State::new(records, checked)));
    let mapped = ms(start);
    // Its buffer is used until the end.
    let _ = std::io::stdout();
    let mark = ftl_alloc::mark();
    let mut krate = 0;
    // SAFETY: nothing changes the session now.
    let first = unsafe { &*state.session }.crates.len();
    let mut parts = vec![];
    state.load(|l, s| {
        if file {
            let path = Path::new(&args[1]);
            // As rustc does it without `--crate-name`.
            let name = path.file_stem().map_or("main".into(), |n| n.to_string_lossy().replace('-', "_"));
            krate = l.file(s, &name, path);
        } else {
            parts = l.build(s, Path::new(&args[1]), |r| !kept || changed.split(',').any(|c| r.hash == c));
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
    if kept {
        let mut gone = vec![true; first];
        state.library.own.iter().chain(&parts).filter(|&&k| k < first).for_each(|&k| gone[k] = false);
        state.low.as_mut().expect("an image has it").go_on_without(gone);
    }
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
    let full = std::env::var_os("FTL_NOOPT").is_none() && std::env::var_os("FTL_QUICK").is_none();
    // Only what was loaded, and what came after it, is where an image can be.
    let place = if full && !check && main.is_some() && from.is_some() { place_to_keep() } else { None };
    low.stays = place.is_some();
    low.unwinds = !low.c.r.s.crates[krate].unit.cfg.contains(&("panic".into(), Some("abort".into())));
    if !full {
        low.start_over();
    }
    let mut seen = match main {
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
    let globals = low.global_assembly();
    let problems = std::mem::take(&mut low.problems);
    // With a place for an image, all is optimized before the process splits, so that both have it.
    let mut before = None;
    let place = place.filter(|_| problems.is_empty() && may_stay());
    let failed = |e: String| -> ! {
        eprintln!("error: {e}");
        std::process::exit(1)
    };
    let ready;
    // The object with all that later builds link again, if there is one: its file, its name, and where things are in it.
    let mut stays = None;
    let (mut m, done, syms, assembly) = if place.is_some() || kept && full && problems.is_empty() {
        let lowered = ms(start);
        let aside = low.make_ready();
        ready = aside.ready;
        let assembly = low.assembly(|s| aside.asm.contains(&s));
        let mut syms = (aside.wanted.clone(), aside.apart.clone());
        if let Some((image, lock)) = place {
            let places = ftl_x64::places(&low.m, &low.parts, &aside.wanted).unwrap_or_else(|e| failed(e));
            let many = low.parts.objects.len();
            for from in objects(&own, many) {
                let name = from.display().to_string();
                let to = beside(&image, &name[own.display().to_string().len()..]);
                if std::fs::hard_link(&from, &to).is_err()
                    && let Err(e) = std::fs::copy(&from, &to)
                {
                    failed(format!("{}: {e}", to.display()));
                }
            }
            low.globals = globals.clone();
            let object = image.file_name().unwrap().to_string_lossy().into_owned();
            stays = Some((image.clone(), object.clone(), places.clone()));
            before = Some(ms(start) - lowered);
            keep(&mut state, &mut Some(Stays { image, id, aside, object, places }));
            drop(lock);
        } else {
            syms.0.append(&mut syms.1);
            syms.0.sort_unstable();
            before = Some(ms(start) - lowered);
        }
        (state.low.as_mut().unwrap().finish_ready(), vec![], syms, assembly)
    } else {
        low.complete(&mut seen);
        let assembly = low.assembly(|s| seen.get(s.idx()) == Some(&true));
        // What objects of earlier builds have is written again.
        (low.parts.places, low.parts.objects) = Default::default();
        let (m, done) = low.finish(&seen);
        ready = done.iter().zip(&m.syms).filter(|(d, s)| d.is_some() && s.def.is_function()).count();
        let all = (0..m.syms.len() as u32).collect();
        (m, done, (all, vec![]), assembly)
    };
    let low = state.low.as_mut().unwrap();
    let names = low.names(syms.0.iter().chain(&syms.1).copied().filter(|&k| m.syms[k as usize].def.is_function()));
    let code = std::mem::take(&mut low.parts);
    let is_new = std::mem::take(&mut low.globals) != globals || !kept || before.is_none();
    let exports = if is_shared { std::mem::take(&mut low.exports) } else { vec![] };
    let mut links: Vec<String> = low.c.r.s.crates.iter().enumerate().filter(|c| !low.is_gone(c.0 as u32)).flat_map(|c| c.1.links.clone()).collect();
    // A crate's own come before those of the crates that it uses.
    let mut seen = std::collections::HashSet::new();
    links.retain(|l| seen.insert(l.clone()));
    links.reverse();
    let mut read = if strict { what_was_read(&state.library, unsafe { &*state.session }) } else { String::new() };
    if stays.is_some() {
        state.library.hashes().filter(|h| low.lent.contains(&(h.1 as u32))).for_each(|h| read += &format!("lent {}\n", h.0));
        read += "keeps\n";
    }
    // The process ends soon, and gives everything back at once.
    let (low, session) = (&raw mut *low, state.session);
    std::mem::forget(state);
    let lowered = ms(start) - before.unwrap_or(0.0);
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
    let functions = syms.0.iter().chain(&syms.1).filter(|&&k| m.syms[k as usize].def.is_function()).count();
    let mut rest = (done, syms, code, (assembly, globals), names, (exports, links));
    if before.is_none() && (functions - ready.min(functions) > ftl_lower::MANY || std::env::var_os("FTL_PACK").is_some()) {
        // What needs the most goes first, so that there is room for the copies.
        // SAFETY: nothing uses the session or what was made with it any more.
        unsafe {
            (*low).give_back();
            (*session).text = String::new();
        }
        // SAFETY: of what was made since the mark, only the module and `rest` are used from here on, and the
        // copies have all of their parts. The names that a build is known by are older.
        (m, rest) = unsafe {
            mark.release(|| {
                let new = (m.clone(), rest.clone());
                std::mem::forget((m, rest, problems));
                new
            })
        };
    }
    let (done, syms, mut code, (assembly, globals), names, (exports, links)) = rest;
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
    if before.is_none() && std::env::var_os("FTL_NOOPT").is_none() {
        ftl_opt::optimize_rest(&mut m, if full { ftl_opt::Level::Full } else { ftl_opt::Level::Quick }, &done);
    }
    dump(&m, "FTL_DUMP_OPT");
    let optimized = ms(start);
    let optimizing = before.unwrap_or(optimized - lowered);
    let write = |to: &Path, wanted: &ftl_x64::Wanted| {
        let file = std::fs::File::create(to).map_err(|e| e.to_string());
        file.and_then(|f| ftl_x64::write_program(&m, wanted, &names, f)).unwrap_or_else(|e| failed(format!("{}: {e}", to.display())));
    };
    let assembled = |text: &str, to: PathBuf| {
        assemble(text, &to).unwrap_or_else(|e| failed(e));
        println!("object {}", to.display());
    };
    let base = stays.as_ref().map_or(&own, |s| &s.0);
    if let Some((image, name, places)) = &stays {
        let at = format!(".{}", code.objects.len());
        write(&beside(image, &(at.clone() + ".o")), &ftl_x64::Wanted { parts: &code, syms: &syms.0, name: Some(name) });
        if !assembly.is_empty() {
            assemble(&assembly, &beside(image, &(at + ".asm.o"))).unwrap_or_else(|e| failed(e));
        }
        code.places.resize(m.syms.len(), Default::default());
        places.iter().for_each(|&(k, p)| code.places[k as usize] = p);
        code.objects.push(name.clone());
    } else if !assembly.is_empty() {
        assembled(&assembly, output.with_extension("asm.o"));
    }
    write(output, &ftl_x64::Wanted { parts: &code, syms: if stays.is_some() { &syms.1 } else { &syms.0 }, name: None });
    objects(base, code.objects.len()).iter().for_each(|o| println!("object {}", o.display()));
    if !globals.is_empty() {
        let kept_one = beside(base, ".global.o");
        match (stays.is_some(), is_new) {
            (false, true) => assembled(&globals, output.with_extension("global.o")),
            (true, _) => assembled(&globals, kept_one),
            (false, false) => println!("object {}", kept_one.display()),
        }
    }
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
        optimizing,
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

/// Lets the system's assembler translate what `asm!` needs it for.
fn assemble(text: &str, object: &Path) -> Result<(), String> {
    let cc = std::env::var_os("CC").unwrap_or_else(|| "cc".into());
    let source = object.with_extension("s");
    std::fs::write(&source, &*without_comments(text)).map_err(|e| format!("{}: {e}", source.display()))?;
    let r = std::process::Command::new(&cc).arg("-c").arg("-o").arg(object).arg(&source).output();
    let r = r.map_err(|e| format!("{} cannot be started: {e}", cc.display()))?;
    if !r.status.success() {
        return Err(format!("the assembler refuses the code of an `asm!`:\n{}", String::from_utf8_lossy(&r.stderr)));
    }
    if std::env::var_os("FTL_ASM").is_none() {
        let _ = std::fs::remove_file(&source);
    }
    Ok(())
}
