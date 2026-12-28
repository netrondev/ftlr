//! One call of the compiler by cargo.
//!
//! A library is not compiled by itself: what would be its `.rlib` notes how it was to be compiled.
//! A program is compiled with all that it uses, from the notes of its libraries.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt::Write;
use std::hash::{Hash, Hasher};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::kept::{self, Kept, Part, Use};
use crate::{fail, home};

const MARK: &str = "ftlr unit 1\n";
/// Between the parts of a note.
const PART: &str = "\n\x01\n";

/// How a crate is compiled.
#[derive(Clone, Default)]
struct Note {
    /// The directory, and the arguments of rustc.
    args: Vec<String>,
    env: Vec<(String, String)>,
}

impl Note {
    fn write(&self) -> String {
        let env: Vec<String> = self.env.iter().map(|(n, v)| format!("{n}={v}")).collect();
        format!("{MARK}{}{PART}{}", self.args.join("\0"), env.join("\0"))
    }
    fn read(path: &Path) -> Note {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let Some((args, env)) = text.strip_prefix(MARK).and_then(|t| t.split_once(PART)) else {
            fail(&format!("{} was not made by ftlr; `cargo ftlr clean` helps if it is from another version", path.display()))
        };
        let env = env.split('\0').filter_map(|e| e.split_once('='));
        Note { args: args.split('\0').map(Into::into).collect(), env: env.map(|(a, b)| (a.into(), b.into())).collect() }
    }
    /// The values of an option that is written as `name value` or `name=value`.
    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.args.iter().enumerate().skip(1).filter_map(move |(k, a)| {
            let short = name.len() == 2;
            match a.strip_prefix(name)? {
                "" => self.args.get(k + 1).map(|s| s.as_str()),
                rest if short => Some(rest),
                rest => rest.strip_prefix('='),
            }
        })
    }
    fn one<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.all(name).last()
    }
    /// The value of `-C name=..`.
    fn codegen<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.all("-C").chain(self.all("--codegen")).filter_map(|v| v.split_once('=')).filter(|v| v.0 == name).map(|v| v.1).last()
    }
    fn has(&self, flag: &str) -> bool {
        self.args.iter().any(|a| a == flag)
    }
    fn name(&self) -> &str {
        self.one("--crate-name").unwrap_or("")
    }
    /// The end of the names of its files, which tells it apart from other builds of the same crate.
    fn extra(&self) -> &str {
        self.codegen("extra-filename").unwrap_or("")
    }
    fn root(&self) -> Option<PathBuf> {
        let is_value = |k: usize| matches!(self.args[k].as_str(), "--crate-name" | "--cfg" | "--extern" | "-C" | "-L" | "-l" | "--check-cfg" | "--out-dir");
        let k = (1..self.args.len()).find(|&k| self.args[k].ends_with(".rs") && !self.args[k].starts_with('-') && (k == 1 || !is_value(k - 1)))?;
        Some(Path::new(&self.args[0]).join(&self.args[k]))
    }
    /// Files of the crates that it uses.
    fn externs(&self) -> Vec<PathBuf> {
        self.all("--extern").filter_map(|e| Some(PathBuf::from(e.split_once('=')?.1))).collect()
    }
}

/// Names of variables that cargo sets for a crate.
fn is_for_crate(name: &str) -> bool {
    const CARGO: [&str; 8] = [
        "CARGO_PKG_",
        "CARGO_MANIFEST_",
        "CARGO_CRATE_NAME",
        "CARGO_BIN_",
        "CARGO_PRIMARY_PACKAGE",
        "CARGO_TARGET_TMPDIR",
        "CARGO_RUSTC_CURRENT_DIR",
        "OUT_DIR",
    ];
    CARGO.iter().any(|c| name.starts_with(c))
}

/// Removes what the compiler was given, unless `FTLR_KEEP` asks for it to stay.
fn discard(records: &Path) {
    if std::env::var_os("FTLR_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(records);
    }
}

/// For work on ftlr: adds a line to the file that `FTLR_TIMES` names. Cargo would repeat messages in later builds.
fn note_time(what: std::fmt::Arguments) {
    if let Some(p) = std::env::var_os("FTLR_TIMES")
        && let Ok(mut f) = std::fs::File::options().append(true).create(true).open(p)
    {
        let _ = std::io::Write::write_fmt(&mut f, format_args!("{what}\n"));
    }
}
fn told<T>(what: &str, name: &str, step: impl FnOnce() -> T) -> T {
    let start = std::time::Instant::now();
    let r = step();
    note_time(format_args!("{:6.1} ms {what} {name}", start.elapsed().as_secs_f64() * 1e3));
    r
}

const TARGET: &str = "x86_64-unknown-linux-gnu";

pub fn compile(rustc: &OsString, given: &[OsString]) -> ExitCode {
    let mut args = vec![std::env::current_dir().unwrap_or_default().display().to_string()];
    for a in given {
        let a = a.to_string_lossy();
        // Cargo puts long command lines into a file.
        match a.strip_prefix('@').and_then(|f| std::fs::read_to_string(f).ok()) {
            Some(text) => args.extend(text.lines().map(Into::into)),
            None => args.push(a.into_owned()),
        }
    }
    let mut note = Note { args, env: vec![] };
    let root = note.root();
    // Questions about the compiler, and tests of what it can do that build scripts make.
    let outer = std::env::var("FTLR_OUTER").unwrap_or_default();
    let outer: HashSet<&str> = outer.split(',').collect();
    let in_script = std::env::var_os("NUM_JOBS").is_some() && !outer.contains("NUM_JOBS");
    if in_script || root.is_none() || note.name().is_empty() || note.one("--print").is_some() || note.has("-vV") || note.one("--out-dir").is_none() {
        if note.args[1..] == ["-vV"] && !in_script {
            // What cargo tells compilers apart by.
            if let Ok(out) = Command::new(rustc).args(given).output() {
                println!("{}ftlr: {}", String::from_utf8_lossy(&out.stdout), crate::home::identity());
                eprint!("{}", String::from_utf8_lossy(&out.stderr));
                return ExitCode::from(out.status.code().unwrap_or(1) as u8);
            }
        }
        let e = Command::new(rustc).args(given).exec();
        fail(&format!("rustc does not start: {e}"));
    }
    crate::tell::as_asked(&note.args);
    if let Some(t) = note.one("--target").filter(|t| *t != TARGET) {
        fail(&format!("ftlr makes programs for {TARGET} only, not for {t}"));
    }
    note.env = std::env::vars_os()
        .filter_map(|(n, v)| Some((n.into_string().ok()?, v.into_string().ok()?)))
        .filter(|(n, _)| is_for_crate(n) || !outer.contains(n.as_str()) && !is_of_tools(n))
        .collect();
    note.env.sort();
    unit(&note, &root.unwrap())
}

/// What cargo, rustup and this program set for each compiler, whatever the crate. A build script may set
/// others that begin alike, as `RUSTC_VERSION_TEXT`.
fn is_of_tools(name: &str) -> bool {
    let known = [
        "CARGO",
        "CARGO_HOME",
        "CARGO_INCREMENTAL",
        "CARGO_MAKEFLAGS",
        "CARGO_TARGET_DIR",
        "LD_LIBRARY_PATH",
        "RUSTC",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUST_RECURSION_COUNT",
    ];
    known.contains(&name) || name.starts_with("FTLR_") || name.starts_with("RUSTUP_")
}

fn unit(note: &Note, root: &Path) -> ExitCode {
    let out = Path::new(&note.args[0]).join(note.one("--out-dir").unwrap());
    let (name, extra) = (note.name(), note.extra());
    let kinds: Vec<&str> = note.all("--crate-type").flat_map(|k| k.split(',')).collect();
    let test = note.has("--test");
    let emit: Vec<&str> = note.all("--emit").flat_map(|e| e.split(',')).map(|e| e.split('=').next().unwrap()).collect();
    let (link, metadata) = (emit.is_empty() || emit.contains(&"link"), emit.contains(&"metadata"));
    let file = |ending: &str| out.join(format!("lib{name}{extra}.{ending}"));
    let is_macro = kinds.contains(&"proc-macro") && !test;
    let is_library = !test && !is_macro && kinds.iter().any(|k| matches!(*k, "lib" | "rlib" | "dylib"));
    // What other languages can use: `cdylib` and `staticlib`.
    let foreign: Vec<PathBuf> =
        if test { vec![] } else { [("cdylib", "so"), ("staticlib", "a")].iter().filter(|k| kinds.contains(&k.0)).map(|k| file(k.1)).collect() };
    let is_program = test || (!is_library && !is_macro && foreign.is_empty());
    let program = out.join(format!("{name}{extra}"));

    let mut made = vec![];
    if metadata {
        made.push(if is_program && !is_library { out.join(format!("lib{name}{extra}.rmeta")) } else { file("rmeta") });
    }
    if link {
        if is_library || is_macro {
            made.push(file(if is_library { "rlib" } else { "so" }));
        } else if is_program {
            made.push(program.clone());
        }
        made.extend(foreign.iter().cloned());
    }
    let list = out.join(format!("{name}{extra}.d"));
    let lists = emit.contains(&"dep-info");
    let hashed = note.all("-Z").any(|z| z == "checksum-hash-algorithm=blake3");
    if lists {
        made.push(list.clone());
        write(&list, &sources(&files_of(root), &[], &made, hashed));
    }
    // Once a crate is compiled it is known what it and those that it uses are made of.
    let tell = |b: &Built| {
        if lists {
            let mut files = vec![root.to_path_buf()];
            files.extend(b.uses.iter().filter_map(|u| if let Use::File(_, p) = u { Some(p.clone()) } else { None }).filter(|p| p != root));
            let mut names: Vec<&str> = b.uses.iter().filter_map(|u| if let Use::Variable(_, n) = u { Some(n.as_str()) } else { None }).collect();
            names.sort();
            names.dedup();
            write(&list, &sources(&files, &names, &made, hashed));
        }
    };
    if is_library {
        for m in &made {
            if m.extension().is_some_and(|e| e == "rlib" || e == "rmeta") {
                write(m, &note.write());
            }
        }
        // For `["lib", "dylib"]` cargo names both to the users of the crate, who need only one.
        if link && kinds.contains(&"dylib") {
            write(&file("so"), &note.write());
        }
        // Others that wait for this can start.
        if metadata && note.all("--json").any(|j| j.contains("artifacts")) {
            eprintln!("{{\"$message_type\":\"artifact\",\"artifact\":{:?},\"emit\":\"metadata\"}}", file("rmeta").display().to_string());
        }
    }
    let primary = std::env::var_os("CARGO_PRIMARY_PACKAGE").is_some();
    if is_library || !link && !is_macro {
        // Otherwise the programs that use a library tell what is wrong with it.
        let wanted = primary && std::env::var("FTLR_WANTED").as_deref() != Ok("programs");
        if !is_library && metadata {
            write(&made[0], &note.write());
        }
        if wanted {
            let Some(built) = ftlr(note, &out, Make::Nothing, false) else { return ExitCode::FAILURE };
            tell(&built);
        }
    }
    if link && !foreign.is_empty() && (primary || !is_library) {
        let Some(built) = ftlr(note, &out, Make::Foreign, false) else { return ExitCode::FAILURE };
        tell(&built);
        for f in &foreign {
            let _ = std::fs::remove_file(f);
            if !(if f.extension().is_some_and(|e| e == "a") { archived(&built, f) } else { is_done(linked(&built, f, true)) }) {
                return ExitCode::FAILURE;
            }
        }
        discard(&built.records);
    }
    if link && is_library && !primary {
        // Nobody uses that of a dependency, but cargo builds the crate again if the file is not there.
        foreign.iter().for_each(|f| write(f, &note.write()));
    }
    if !is_program && !is_macro || !link && !is_macro {
        return ExitCode::SUCCESS;
    }
    let Some(mut built) = ftlr(note, &out, Make::Program, false) else { return ExitCode::FAILURE };
    let exe = if is_macro { out.join(format!("{name}{extra}.macros")) } else { program };
    let mut done = linked(&built, &exe, false);
    // The functions of a crate that is a different one now can ask for what is not there any more.
    if built.went_on && done.as_ref().is_err_and(|e| e.contains("/image-")) {
        let Some(new) = ftlr(note, &out, Make::Program, true) else { return ExitCode::FAILURE };
        built = new;
        done = linked(&built, &exe, false);
    }
    tell(&built);
    if !is_done(done) {
        return ExitCode::FAILURE;
    }
    if is_macro {
        // Users of the macros see their declarations, and ask the program for the rest.
        let declared = out.join(format!("{name}{extra}.declared.rs"));
        let _ = std::fs::rename(built.object.with_extension("declared.rs"), &declared);
        let args = [
            &note.args[0],
            "--crate-name",
            name,
            "--edition=2021",
            &declared.display().to_string(),
            "--proc-macro",
            &exe.display().to_string(),
            "-C",
            "panic=unwind",
            "-C",
            &format!("extra-filename={extra}"),
        ];
        let stub = Note { args: args.map(String::from).to_vec(), env: vec![] };
        for ending in ["so", "rmeta"] {
            if ending == "so" || metadata {
                write(&file(ending), &stub.write());
            }
        }
    }
    discard(&built.records);
    ExitCode::SUCCESS
}

fn write(path: &Path, text: &str) {
    if let Err(e) = std::fs::write(path, text) {
        fail(&format!("{} cannot be written: {e}", path.display()));
    }
}

/// The files of a crate that may change, or a bit more, as its modules are only looked for later.
fn files_of(root: &Path) -> Vec<PathBuf> {
    /// In the directory of the package itself are also `target` and what has nothing to do with it.
    fn walk(dir: &Path, all: bool, files: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let (Ok(kind), path) = (e.file_type(), e.path()) else { continue };
            let is_source = all || path.extension().is_some_and(|e| e == "rs");
            let is_other = !all && (e.file_name() == "target" || e.file_name().to_string_lossy().starts_with('.'));
            if kind.is_dir() && !is_other && !path.join("Cargo.toml").exists() {
                walk(&path, all, files);
            } else if kind.is_file() && is_source && path != files[0] {
                files.push(path);
            }
        }
    }
    let mut files = vec![root.to_path_buf()];
    let text = root.display().to_string();
    let fixed = text.contains("/registry/src/") || text.contains("/git/checkouts/");
    if !fixed && root.file_name().is_none_or(|n| n != "build.rs") {
        let dir = root.parent().unwrap();
        walk(dir, !dir.join("Cargo.toml").exists(), &mut files);
        files[1..].sort();
    }
    files
}

/// What cargo reads to see whether a crate changed: files, and variables with their values. If the
/// files are `hashed`, it compares what is in them rather than their times.
fn sources(files: &[PathBuf], names: &[&str], made: &[PathBuf], hashed: bool) -> String {
    let escaped: Vec<String> = files.iter().map(|f| f.display().to_string().replace(' ', "\\ ")).collect();
    let mut s = String::new();
    for m in made {
        let _ = writeln!(s, "{}: {}\n", m.display().to_string().replace(' ', "\\ "), escaped.join(" "));
    }
    for f in &escaped {
        let _ = writeln!(s, "{f}:");
    }
    for n in names {
        let value = std::env::var(n).map(|v| format!("={}", v.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r")));
        let _ = writeln!(s, "# env-dep:{n}{}", value.unwrap_or_default());
    }
    for f in files.iter().filter(|_| hashed) {
        if let Ok(data) = std::fs::read(f) {
            let _ = writeln!(s, "# checksum:blake3={} file_len:{} {}", crate::blake3::hash(&data), data.len(), f.display());
        }
    }
    s
}

/// What tells a crate apart whose files have no hash in their names, as those of a `cdylib`, which
/// may also be a library, do not: where they are.
fn label(file: &Path) -> Option<String> {
    let stem = file.file_stem()?.to_string_lossy();
    if stem.contains('-') {
        return None;
    }
    let mut h = std::hash::DefaultHasher::new();
    file.with_extension("").hash(&mut h);
    Some(format!("-{:016x}", h.finish()))
}

struct Built {
    records: PathBuf,
    object: PathBuf,
    /// Others that belong to the program.
    objects: Vec<PathBuf>,
    /// Whether some of these are from earlier builds.
    went_on: bool,
    /// Arguments for the linker.
    link: Vec<String>,
    /// The names that code in other languages can use.
    exports: Vec<String>,
    /// Libraries in C that become part of a `staticlib`.
    bundled: Vec<String>,
    /// What the crate and those that it uses are made of.
    uses: Vec<Use>,
}

#[derive(Clone, Copy, PartialEq)]
enum Make {
    Program,
    /// A library for other languages.
    Foreign,
    /// Only errors.
    Nothing,
}

/// Compiles a crate with all that it uses, without earlier builds if it is to be `fresh`.
fn ftlr(note: &Note, out: &Path, make: Make, fresh: bool) -> Option<Built> {
    let start = std::time::SystemTime::now();
    let home = home::dir();
    let records = out.join(format!("{}{}.ftlr", note.name(), note.extra()));
    let _ = std::fs::remove_dir_all(&records);
    std::fs::create_dir_all(&records).unwrap_or_else(|e| fail(&format!("{} cannot be made: {e}", records.display())));
    let is_macro = note.all("--crate-type").any(|k| k == "proc-macro") && !note.has("--test");
    let mut seen = HashSet::new();
    let mut left = vec![note.clone()];
    let (mut link, mut exports, mut bundled) = (vec![], vec![], vec![]);
    // Build scripts and macros hardly ever change.
    let may_keep = make == Make::Program && !is_macro && note.codegen("incremental").is_some() && kept::most() > 0;
    let may_keep = may_keep && !note.name().starts_with("build_script_");
    let mut parts = vec![];
    // By hash: where the build script writes, and the names of variables that cargo sets.
    let mut given: std::collections::HashMap<String, (Option<PathBuf>, HashSet<String>)> = Default::default();
    while let Some(mut n) = left.pop() {
        // Programs may have no `extra-filename`.
        let hash = if n.extra().is_empty() { "-program".to_string() } else { n.extra().to_string() };
        if n.extra().is_empty() {
            n.args.extend(["-C".into(), format!("extra-filename={hash}")]);
        }
        for e in n.externs() {
            let label = label(&e);
            if seen.insert(e.clone()) {
                let mut other = Note::read(&e);
                if let Some(l) = &label {
                    other.args.extend(["-C".into(), format!("extra-filename={l}")]);
                }
                left.push(other);
            }
            if let Some(l) = label {
                let (from, to) = (e.display().to_string(), e.with_extension("").display().to_string() + &l + ".rlib");
                n.args.iter_mut().filter(|a| a.split_once('=').is_some_and(|a| a.1 == from)).for_each(|a| *a = a.replace(&from, &to));
            }
        }
        for l in n.all("-L") {
            link.push(format!("-L{}", l.split_once('=').filter(|l| !l.0.contains('/')).map_or(l, |l| l.1)));
        }
        for l in n.all("-l") {
            let (kind, l) = l.split_once('=').unwrap_or(("", l));
            let l = l.split(':').next().unwrap();
            if kind.starts_with("static") && !kind.contains("-bundle") {
                bundled.push(l.to_string());
            }
            if kind.contains("+whole-archive") {
                link.extend(["-Wl,--whole-archive".into(), format!("-l{l}"), "-Wl,--no-whole-archive".into()]);
            } else {
                link.push(format!("-l{l}"));
            }
        }
        if is_macro && !n.has("--proc-macro") {
            n.args.extend(["--extern".into(), "proc_macro=/libproc_macro-ftl.rlib".into()]);
        }
        // rustc checks arithmetic where it does not optimize.
        let debug =
            n.codegen("debug-assertions").map_or_else(|| matches!(n.codegen("opt-level"), None | Some("0")), |v| matches!(v, "on" | "yes" | "y" | "true"));
        let checks = n.codegen("overflow-checks").map_or(debug, |v| matches!(v, "on" | "yes" | "y" | "true"));
        n.args.retain(|a| !a.starts_with("debug-assertions=") && !a.starts_with("overflow-checks="));
        for (on, what) in [(debug, "debug-assertions=on"), (checks, "overflow-checks=on")] {
            if on {
                n.args.extend(["-C".into(), what.into()]);
            }
        }
        write(&records.join(format!("{}{hash}.args", n.name())), &n.args.join("\0"));
        let env: String = n.env.iter().filter(|e| !e.1.contains('\n')).map(|(a, b)| format!("{a}={b}\n")).collect();
        write(&records.join(format!("{}{hash}.env", n.name())), &env);
        let out_dir = n.env.iter().find(|e| e.0 == "OUT_DIR").map(|e| PathBuf::from(&e.1));
        given.insert(hash.clone(), (out_dir.clone(), n.env.iter().map(|e| e.0.clone()).collect()));
        if may_keep {
            // Which other files it is made of is known from the build before, see `Use`.
            let files: Vec<PathBuf> = n.root().into_iter().chain(n.one("--proc-macro").map(PathBuf::from)).collect();
            // As `--extern` names them.
            let id = |p: PathBuf| p.file_stem().map(|s| s.to_string_lossy()).map(|s| s[s.rfind('-').unwrap_or(0)..].trim_start_matches("lib").to_string());
            let externs = n.all("--extern").filter_map(|e| id(PathBuf::from(e.split_once('=')?.1))).collect();
            let is_fixed = files.first().is_some_and(|f| ["/registry/src/", "/git/checkouts/"].iter().any(|d| f.to_string_lossy().contains(d)));
            parts.push(Part { hash, externs, stamp: kept::stamp((&n.args, &env), &files, out_dir.as_deref()), is_fixed });
        }
    }
    if is_macro {
        let lib = home.join("proc_macro/lib.rs").display().to_string();
        let args = [&*home.display().to_string(), "--crate-name", "proc_macro", &lib, "--edition=2024", "-C", "panic=unwind", "-C", "extra-filename=-ftl"];
        write(&records.join("proc_macro-ftl.args"), &args.join("\0"));
    }
    for a in note.all("-C").filter_map(|v| v.split_once('=')) {
        match a.0 {
            "link-arg" => link.push(a.1.into()),
            "link-args" => link.extend(a.1.split(' ').map(Into::into)),
            _ => {}
        }
    }
    let object = records.join("program.o");
    let _turn = home::turn();
    let mut c = Command::new(home::ftlr());
    c.arg(home.join("library")).arg(&records).arg(if note.extra().is_empty() { "-program" } else { note.extra() }).arg(&object);
    c.env("FTL_IMAGE", home::image()).env("FTL_STRICT", "1");
    match make {
        Make::Program => {}
        Make::Foreign => _ = c.env("FTL_SHARED", "1"),
        Make::Nothing => _ = c.env("FTL_CHECK", "1"),
    }
    let kept = may_keep.then(|| {
        // Cargo may empty the directory of the program before each build.
        let place = Path::new(&note.args[0]).join(note.codegen("incremental").map_or(out, Path::new));
        let mut h = std::hash::DefaultHasher::new();
        records.hash(&mut h);
        let dir = place.join(format!("{}-{:016x}.ftlr", note.name(), h.finish()));
        Kept::new(dir, parts, start)
    });
    let (from, to) = kept.as_ref().map_or((None, None), |k| if fresh { k.start_over() } else { k.find() });
    if let Some(f) = &from {
        c.env("FTL_KEPT", &f.image).env("FTL_CHANGED", &f.open);
    }
    if let Some(image) = &to {
        c.env("FTL_KEEP", image);
    }
    let r = told("compiling", note.name(), || c.output()).unwrap_or_else(|e| fail(&format!("ftlr does not start: {e}")));
    crate::tell::messages(&String::from_utf8_lossy(&r.stderr));
    if !r.status.success() {
        // A signal, or a panic.
        if matches!(r.status.code(), None | Some(101)) {
            c.env("FTL_TRACE", "1");
            let again = c.output().map_or(String::new(), |r| String::from_utf8_lossy(&r.stderr).into_owned());
            let place = again.lines().rev().find_map(|l| l.strip_prefix("in ")).map_or(String::new(), |p| format!(" in `{p}`"));
            crate::tell::error(&format!(
                "ftlr crashed on `{}`{place} ({}); this is a mistake in ftlr, and {} has what it was given",
                note.name(),
                r.status,
                records.display()
            ));
        }
        return None;
    }
    let (mut uses, mut objects, mut lent, mut went_on, mut keeps) = (vec![], vec![], HashSet::new(), false, false);
    for l in String::from_utf8_lossy(&r.stdout).lines() {
        if let Some(l) = l.strip_prefix("link ") {
            link.push(format!("-l{l}"));
        } else if let Some(name) = l.strip_prefix("export ") {
            exports.push(name.to_string());
        } else if let Some(o) = l.strip_prefix("object ") {
            objects.push(o.into());
        } else if l == "kept" {
            went_on = true;
        } else if l == "keeps" {
            keeps = true;
        } else if let Some(h) = l.strip_prefix("lent ") {
            lent.insert(h.to_string());
        } else if l.starts_with("library ") {
            note_time(format_args!("  {l}"));
        } else if let Some((of, path)) = l.strip_prefix("read ").and_then(|l| l.split_once(' ')) {
            // Cargo looks after build scripts, and a file that is missing would always be a change to it.
            let (path, dir) = (PathBuf::from(path), given.get(of).and_then(|g| g.0.as_ref()));
            if given.contains_key(of) && dir.is_none_or(|d| !path.starts_with(d)) && path.exists() {
                uses.push(Use::File(of.into(), path));
            }
        } else if let Some((of, name)) = l.strip_prefix("asked ").and_then(|l| l.split_once(' '))
            && given.get(of).is_some_and(|g| !g.1.contains(name))
            && !is_for_crate(name)
        {
            uses.push(Use::Variable(of.into(), name.into()));
        }
    }
    if let Some(f) = from.filter(|_| went_on && kept::waits()) {
        eprintln!("ftlr: went on from an image without {}", f.open);
    }
    if let Some(k) = kept {
        k.done(&uses, to.as_deref().filter(|_| keeps), &lent);
    }
    if make == Make::Nothing {
        discard(&records);
    }
    Some(Built { records, object, objects, went_on, link, exports, bundled, uses })
}

/// An argument as `cc` reads it from a file.
fn quoted(a: &str) -> String {
    a.chars().flat_map(|c| (c.is_whitespace() || matches!(c, '\\' | '"' | '\'')).then_some('\\').into_iter().chain([c])).collect()
}

/// Packs a library for other languages into an archive, with the libraries in C that it uses.
fn archived(built: &Built, to: &Path) -> bool {
    let mut script = "create all.a\naddmod program.o\n".to_string();
    for name in built.objects.iter().filter_map(|o| o.file_name()) {
        let _ = writeln!(script, "addmod {}", name.to_string_lossy());
    }
    let folders: Vec<&str> = built.link.iter().filter_map(|l| l.strip_prefix("-L")).collect();
    for (k, l) in built.bundled.iter().enumerate() {
        // `ar` does not take every character in names.
        if let Some(from) = folders.iter().map(|d| Path::new(d).join(format!("lib{l}.a"))).find(|p| p.exists()) {
            let _ = std::fs::copy(from, built.records.join(format!("{k}.a")));
            let _ = writeln!(script, "addlib {k}.a");
        }
    }
    script += "save\nend\n";
    write(&built.records.join("ar.txt"), &script);
    let given = std::fs::File::open(built.records.join("ar.txt")).unwrap_or_else(|e| fail(&e.to_string()));
    let r = Command::new("ar").arg("-M").current_dir(&built.records).stdin(given).output().unwrap_or_else(|e| fail(&format!("`ar` does not start: {e}")));
    let made = built.records.join("all.a");
    if !r.status.success() || !made.exists() {
        crate::tell::error(&format!("`ar` failed\n{}", String::from_utf8_lossy(&r.stderr)));
        return false;
    }
    std::fs::rename(made, to).unwrap_or_else(|e| fail(&format!("{} cannot be written: {e}", to.display())));
    true
}

/// Tells an error of `linked`.
fn is_done(r: Result<(), String>) -> bool {
    r.inspect_err(|e| crate::tell::error(&format!("linking with `cc` failed\n{e}"))).is_ok()
}

fn linked(built: &Built, exe: &Path, shared: bool) -> Result<(), String> {
    let mut args = vec!["-o".to_string(), exe.display().to_string(), built.object.display().to_string()];
    args.extend(built.objects.iter().map(|o| o.display().to_string()));
    if shared {
        // Only what has `#[no_mangle]` or `#[export_name]` is seen from outside.
        let names: String = built.exports.iter().map(|e| format!("\"{e}\"; ")).collect();
        let list = built.records.join("exports");
        write(&list, &format!("{{ {}local: *; }};\n", if names.is_empty() { names } else { format!("global: {names}") }));
        args.extend(["-shared".into(), format!("-Wl,--version-script={}", list.display())]);
    }
    let is_path = |l: &&String| l.starts_with("-L");
    // Every crate names the folders of all others that it uses.
    let mut seen = std::collections::HashSet::new();
    args.extend(built.link.iter().filter(is_path).filter(|&l| seen.insert(l)).cloned());
    args.extend(built.link.iter().filter(|l| !is_path(l)).cloned());
    if let Some(d) = home::linker() {
        args.extend([format!("-B{}", d.display()), "-fuse-ld=lld".into()]);
    }
    args.extend(["-lgcc_s", "-lm"].map(Into::into));
    let mut c = Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()));
    // Large programs have more than a command may have.
    if args.iter().map(|a| a.len() + 1).sum::<usize>() > 100_000 {
        let list = built.records.join("link.args");
        let text: String = args.iter().map(|a| quoted(a) + "\n").collect();
        std::fs::write(&list, text).unwrap_or_else(|e| fail(&format!("{}: {e}", list.display())));
        c.arg(format!("@{}", list.display()));
    } else {
        c.args(args);
    }
    match told("linking", &exe.display().to_string(), || c.output()) {
        Ok(r) if r.status.success() => Ok(()),
        Ok(r) => Err(String::from_utf8_lossy(&r.stderr).into_owned()),
        Err(e) => fail(&format!("`cc` does not start: {e}")),
    }
}
