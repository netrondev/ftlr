//! Where the standard library and its image are kept, and how they get there.

use std::fs::File;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::fail;

/// The standard library that this version of ftlr was tested with, as rustup would install it.
const SOURCE: &str = "https://static.rust-lang.org/dist/2026-12-27/rust-src-nightly.tar.xz";
const SHA256: &str = "61c1adb1c7e47eddf239a37709491b4cb89fdb64875964034f0323827dba32fb";
/// Flags for each of its crates.
const LIBRARY: [&str; 3] = ["-C", "panic=unwind", "-C"];
/// How its crates are compiled.
const CRATES: &str = include_str!("library.txt");
/// The `proc_macro` that procedural macros are compiled with.
const PROC_MACRO: &str = include_str!("../../../tools/proc_macro/lib.rs");
const SPACES: &str = include_str!("../../ftl-expand/src/spaces.rs");

pub fn dir() -> PathBuf {
    let base = std::env::var_os("FTLR_HOME").map(PathBuf::from).unwrap_or_else(|| {
        let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        let cache = cache.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")));
        cache.unwrap_or_else(|| fail("neither FTLR_HOME nor HOME is set")).join("ftlr")
    });
    std::path::absolute(base).unwrap_or_else(|e| fail(&e.to_string())).join(env!("CARGO_PKG_VERSION"))
}

/// The compiler, which is installed next to this program.
pub fn ftlr() -> PathBuf {
    let own = std::env::current_exe().and_then(|p| p.canonicalize()).unwrap_or_default();
    own.with_file_name("ftlr")
}

/// The directory with the `ld.lld` that comes with rustc, which is faster than most.
pub fn linker() -> Option<PathBuf> {
    let known = dir().join("linker");
    if let Ok(p) = std::fs::read_to_string(&known) {
        return Some(PathBuf::from(p)).filter(|p| p.join("ld.lld").exists());
    }
    let out = Command::new("rustc").args(["--print", "sysroot"]).output().ok()?;
    let p = Path::new(String::from_utf8_lossy(&out.stdout).trim()).join("lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld");
    let _ = std::fs::write(known, p.display().to_string());
    Some(p).filter(|p| p.join("ld.lld").exists())
}

/// Locks a file until the result is dropped.
pub fn lock(path: &Path, wait: bool) -> Option<File> {
    let f = File::options().create(true).truncate(false).write(true).open(path).ok()?;
    if wait {
        f.lock().ok()?
    } else {
        f.try_lock().ok()?
    }
    Some(f)
}

/// A line of what the system says about its memory, in GB.
pub fn memory(what: &str) -> Option<usize> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    Some(info.lines().find_map(|l| l.strip_prefix(what)?.trim().strip_suffix(" kB")?.parse::<usize>().ok())? >> 20)
}

/// Waits until there is memory for one more compilation.
pub fn turn() -> Option<File> {
    let given = std::env::var("FTLR_JOBS").ok().and_then(|n| n.parse::<usize>().ok());
    let gb = memory("MemTotal:").unwrap_or(8);
    let most = given.unwrap_or(gb / 2).max(1);
    let turns = dir().join("turns");
    std::fs::create_dir_all(&turns).ok()?;
    loop {
        if let Some(f) = (0..most).find_map(|k| lock(&turns.join(k.to_string()), false)) {
            return Some(f);
        }
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
}

/// Changes whenever this program lists the library in another way.
fn mark() -> String {
    let mut h = std::hash::DefaultHasher::new();
    (CRATES, PROC_MACRO, SPACES, LIBRARY).hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Tells builds of ftlr apart, so that cargo compiles again after an update.
pub fn identity() -> String {
    let mut h = std::hash::DefaultHasher::new();
    let own = std::env::current_exe().unwrap_or_default();
    for p in [own, ftlr()] {
        let m = std::fs::metadata(p).ok();
        m.map(|m| (m.len(), m.modified().ok())).hash(&mut h);
    }
    format!("{}-{:016x}", env!("CARGO_PKG_VERSION"), h.finish())
}

/// The library as this build of the compiler has it in memory. Another build has another file, so
/// that two of them, of which cargo runs many at once, do not take turns in replacing it.
pub fn image() -> PathBuf {
    let mut h = std::hash::DefaultHasher::new();
    std::fs::metadata(ftlr()).ok().map(|m| (m.len(), m.modified().ok())).hash(&mut h);
    dir().join(format!("image-{:016x}", h.finish()))
}

/// The compiler puts `-checked` after the name for programs with overflow checks.
fn has_image() -> bool {
    image().exists() || PathBuf::from(format!("{}-checked", image().display())).exists()
}

/// Removes the images of other builds of the compiler, except for the last one that was made.
fn tidy() {
    let own = image();
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().split('.').next().unwrap_or("").replace("-checked", "")).unwrap_or_default();
    let files: Vec<PathBuf> = std::fs::read_dir(dir()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| name(p).starts_with("image")).collect();
    let time = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let last = files.iter().filter(|p| p.extension().is_none() && **p != own).max_by_key(|p| time(p)).map(|p| name(p));
    for p in files {
        if name(&p) != name(&own) && Some(name(&p)) != last {
            let _ = std::fs::remove_file(p);
        }
    }
}

pub fn setup_once() {
    if !ftlr().exists() {
        fail(&format!("{} is missing: it is installed together with cargo-ftlr", ftlr().display()));
    }
    if !is_ready() {
        setup(None);
    }
    if !has_image() {
        tidy();
    }
}

fn is_ready() -> bool {
    std::fs::read_to_string(dir().join("library/done")).ok().as_deref() == Some(&mark())
}

pub fn setup(library: Option<PathBuf>) {
    let home = dir();
    std::fs::create_dir_all(&home).unwrap_or_else(|e| fail(&format!("{} cannot be made: {e}", home.display())));
    let _lock = lock(&home.join("setup"), true);
    // Another one may have done it while this one waited.
    if library.is_none() && is_ready() {
        return;
    }
    let source = match library {
        Some(l) => l.canonicalize().unwrap_or_else(|e| fail(&format!("{}: {e}", l.display()))),
        None => installed().unwrap_or_else(|| download(&home)),
    };
    let records = home.join("library");
    let _ = std::fs::remove_dir_all(&records);
    std::fs::create_dir_all(&records).unwrap_or_else(|e| fail(&e.to_string()));
    let save = |p: PathBuf, text: String| std::fs::write(&p, text).unwrap_or_else(|e| fail(&format!("{}: {e}", p.display())));
    for part in CRATES.split("crate ").skip(1) {
        let mut lines = part.lines();
        let first: Vec<&str> = lines.next().unwrap().split(' ').collect();
        let root = source.join(first[2]);
        if !root.exists() {
            fail(&format!("{} is missing: this is not the library of {SOURCE}", root.display()));
        }
        let package = root.ancestors().find(|p| p.join("Cargo.toml").exists()).unwrap_or(&source).display().to_string();
        let mut args =
            vec![source.display().to_string(), "--crate-name".into(), first[0].into(), format!("--edition={}", first[1]), root.display().to_string()];
        args.extend(LIBRARY.map(String::from));
        args.push(format!("extra-filename=-{}", first[0]));
        let mut env = format!("CARGO_MANIFEST_DIR={package}\n");
        for l in lines {
            match l.split_once(' ') {
                Some(("cfg", c)) => args.extend(["--cfg".into(), c.into()]),
                Some(("uses", u)) => {
                    let (name, of) = u.split_once(' ').unwrap();
                    args.extend(["--extern".into(), format!("{name}=/lib{of}-{of}.rlib")]);
                }
                Some(("env", e)) => env += &format!("{e}\n"),
                _ => {}
            }
        }
        save(records.join(format!("{}.args", first[0])), args.join("\0"));
        save(records.join(format!("{}.env", first[0])), env);
    }
    std::fs::create_dir_all(home.join("proc_macro")).unwrap_or_else(|e| fail(&e.to_string()));
    save(home.join("proc_macro/lib.rs"), PROC_MACRO.into());
    save(home.join("proc_macro/spaces.rs"), SPACES.into());
    // The first program makes the image.
    save(home.join("first.rs"), "fn main() {}\n".into());
    let mut c = Command::new(ftlr());
    // Most builds are with overflow checks. Those without have an image of their own, made when it is needed.
    c.arg(&records).arg(home.join("first.rs")).arg(home.join("first.o"));
    let r = c.env("FTL_IMAGE", image()).env("FTL_CHECKED", "1").env("FTL_STRICT", "1").output();
    match r {
        Ok(r) if r.status.success() && has_image() => save(records.join("done"), mark()),
        Ok(r) => fail(&format!("the library cannot be compiled\n{}{}", String::from_utf8_lossy(&r.stdout), String::from_utf8_lossy(&r.stderr))),
        Err(e) => fail(&format!("ftlr does not start: {e}")),
    }
    eprintln!("     Library ready in {}", home.display());
}

/// The library of the toolchain that is in use, if it is the right one.
fn installed() -> Option<PathBuf> {
    let out = |a: &[&str]| Some(String::from_utf8_lossy(&Command::new("rustc").args(a).output().ok()?.stdout).trim().to_string());
    if !out(&["-vV"])?.contains("commit-hash: 087137af9877bea8fb2762d1d50d3930e220acb5") {
        return None;
    }
    Some(PathBuf::from(out(&["--print", "sysroot"])?).join("lib/rustlib/src/rust/library")).filter(|p| p.join("vendor").exists())
}

fn download(home: &Path) -> PathBuf {
    let to = home.join("rust-src");
    let library = to.join("rust-src/lib/rustlib/src/rust/library");
    if to.join("done").exists() {
        return library;
    }
    eprintln!(" Downloading the source of the standard library: {SOURCE}");
    let _ = std::fs::remove_dir_all(&to);
    std::fs::create_dir_all(&to).unwrap_or_else(|e| fail(&e.to_string()));
    let file = home.join("rust-src.tar.xz");
    let run = |c: &mut Command| match c.output() {
        Ok(r) if r.status.success() => String::from_utf8_lossy(&r.stdout).into_owned(),
        Ok(r) => fail(&format!("{:?} failed: {}", c.get_program(), String::from_utf8_lossy(&r.stderr))),
        Err(e) => fail(&format!("{:?} does not start: {e}", c.get_program())),
    };
    run(Command::new("curl").args(["--proto", "=https", "-sSfL", "-o"]).arg(&file).arg(SOURCE));
    let sum = run(Command::new("sha256sum").arg(&file));
    if !sum.trim_start_matches('\\').starts_with(SHA256) {
        fail(&format!("{} is not the file that was expected", file.display()));
    }
    run(Command::new("tar").arg("-xf").arg(&file).arg("-C").arg(&to).arg("--strip-components=1"));
    let _ = std::fs::remove_file(&file);
    let _ = std::fs::write(to.join("done"), "");
    library
}
