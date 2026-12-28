//! Builds after a change.
//!
//! The first build of a program only notes what it was made of (`last`). If some crates are different the next
//! time, a process in the background compiles the program once more, and writes down the memory of the compiler
//! with everything ready but these crates. `made` tells the name of that file and what it is of. Builds in which
//! no other crates change go on from there.
//!
//! Cargo decides whether that is done: `incremental = false` in a profile, or `CARGO_INCREMENTAL=0`, turns
//! it off, and it is off for `--release`.

use std::ffi::{CString, c_char, c_int};
use std::hash::{Hash, Hasher};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::home;

/// How long an image stays when there are too many, for those of one package not to push out each other.
const UNUSED: Duration = Duration::from_secs(600);
/// GB of memory that have to be free, which is also the most that is used.
const FREE: u64 = 4;
/// GB that have to be free on the disk, so that it is not filled up.
const FREE_ON_DISK: u64 = 10;

/// One crate of a program.
pub struct Part {
    pub hash: String,
    /// The hashes of the crates that it uses.
    pub externs: Vec<String>,
    /// Changes with whatever the crate is made of.
    pub stamp: String,
}

pub struct Kept {
    /// In the directory for incremental builds that cargo names.
    dir: PathBuf,
    krate: String,
    parts: Vec<Part>,
    /// What the last build that did not go on from an image told about files and variables.
    uses: Vec<Use>,
}

/// Something outside of a crate's own directory that it depends on.
pub enum Use {
    /// By the hash of the crate.
    File(String, PathBuf),
    Variable(String, String),
}

/// How many programs are kept, in all packages. Each takes one to four GB.
pub fn most() -> usize {
    std::env::var("FTLR_KEPT").ok().and_then(|n| n.parse().ok()).unwrap_or(4)
}

/// Changes with a file.
fn about(p: &Path) -> Option<(&Path, u64, Option<std::time::SystemTime>)> {
    std::fs::metadata(p).ok().map(|m| (p, m.len(), m.modified().ok()))
}

/// What a crate is made of, as far as cargo knows it, too: `given` are its arguments and variables.
pub fn stamp(given: impl Hash, files: &[PathBuf], out_dir: Option<&Path>) -> String {
    let mut h = std::hash::DefaultHasher::new();
    given.hash(&mut h);
    let mut add = |p: &Path| about(p).hash(&mut h);
    files.iter().for_each(|f| add(f));
    // Build scripts write there.
    let mut left: Vec<PathBuf> = out_dir.map(Into::into).into_iter().collect();
    while let Some(d) = left.pop() {
        let mut all: Vec<_> = std::fs::read_dir(d).into_iter().flatten().flatten().collect();
        all.sort_by_key(|e| e.file_name());
        for e in all {
            if e.file_type().is_ok_and(|t| t.is_dir()) { left.push(e.path()) } else { add(&e.path()) }
        }
    }
    format!("{:016x}", h.finish())
}

/// The compiler and the library that an image is of.
fn version() -> String {
    home::image().file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// What is noted when there can be no image without these crates, so that it is not tried each time.
fn refusal(open: &str) -> String {
    format!("{} {open}", version())
}

impl Kept {
    pub fn new(dir: PathBuf, krate: &str, mut parts: Vec<Part>) -> Kept {
        parts.sort_by(|a, b| a.hash.cmp(&b.hash));
        let read = |l: &str| match l.splitn(3, ' ').collect::<Vec<_>>()[..] {
            ["read", h, p] => Some(Use::File(h.into(), p.into())),
            ["asked", h, n] => Some(Use::Variable(h.into(), n.into())),
            _ => None,
        };
        let uses = std::fs::read_to_string(dir.join("uses")).unwrap_or_default().lines().filter_map(read).collect();
        Kept { dir, krate: krate.into(), parts, uses }.stamped()
    }
    /// Adds what the crates use to their stamps.
    fn stamped(mut self) -> Kept {
        for p in &mut self.parts {
            let mut h = std::hash::DefaultHasher::new();
            for u in &self.uses {
                match u {
                    Use::File(of, f) if *of == p.hash => about(f).hash(&mut h),
                    Use::Variable(of, n) if *of == p.hash => (n, std::env::var_os(n)).hash(&mut h),
                    _ => {}
                }
            }
            p.stamp = format!("{}-{:016x}", p.stamp.split('-').next().unwrap(), h.finish());
        }
        self
    }
    fn list(&self) -> String {
        self.parts.iter().map(|p| format!("{} {}\n", p.hash, p.stamp)).collect()
    }
    /// The hashes of the crates that are not as in a list, if it has the same ones.
    fn different(&self, list: &str) -> Option<Vec<&str>> {
        let old: Vec<(&str, &str)> = list.lines().filter_map(|l| l.split_once(' ')).collect();
        let same = old.len() == self.parts.len() && old.iter().zip(&self.parts).all(|(o, p)| o.0 == p.hash);
        same.then(|| old.iter().zip(&self.parts).filter(|(o, p)| o.1 != p.stamp).map(|(_, p)| &*p.hash).collect())
    }
    /// The name of the image, the crates that it leaves open, and the list of what it was made of.
    fn made(&self) -> Option<(String, String, String)> {
        let text = std::fs::read_to_string(self.dir.join("made")).ok()?;
        let (first, list) = text.split_once('\n')?;
        let [of, name, open] = first.split(' ').collect::<Vec<_>>()[..] else { return None };
        (of == version()).then(|| (name.to_string(), open.to_string(), list.to_string()))
    }
    /// The image to go on from, and the crates that have to be loaded then.
    pub fn find(&self) -> Option<(PathBuf, String)> {
        let (name, open, list) = self.made()?;
        let is_open = |h: &&str| open.split(',').any(|o| o == *h);
        if !self.different(&list)?.iter().all(is_open) {
            return None;
        }
        let _ = std::fs::write(self.dir.join("used"), "");
        Some((self.dir.join(name), open))
    }
    /// After an image could not be used. Another one may have taken its place.
    pub fn forget(&self, image: &Path) {
        if self.made().is_some_and(|m| self.dir.join(m.0) == image) {
            let _ = std::fs::remove_file(self.dir.join("made"));
        }
    }
    /// These crates and all that use them, with commas between them.
    fn with_users<'a>(&'a self, mut all: Vec<&'a str>) -> String {
        all.sort();
        all.dedup();
        loop {
            let more = self.parts.iter().find(|p| !all.contains(&&*p.hash) && p.externs.iter().any(|e| all.contains(&&**e)));
            let Some(p) = more else { return all.join(",") };
            all.push(&p.hash);
        }
    }
    /// After a build that did not go on from an image: has the next one made if this one shows what is being
    /// worked on. `records` are what the compiler was given; whether they are still needed is the result.
    pub fn done(mut self, records: &Path, uses: Vec<Use>) -> bool {
        let text = |u: &Use| match u {
            Use::File(h, p) => format!("read {h} {}\n", p.display()),
            Use::Variable(h, n) => format!("asked {h} {n}\n"),
        };
        let text: String = uses.iter().map(text).collect();
        self.uses = uses;
        self = self.stamped();
        let last = std::fs::read_to_string(self.dir.join("last")).unwrap_or_default();
        let _ = std::fs::create_dir_all(&self.dir);
        let write = |name: &str, text: String| std::fs::write(self.dir.join(name), text).is_ok();
        if !write("uses", text) || !write("last", format!("{}\n{}", version(), self.list())) {
            return false;
        }
        // After an update of the compiler, all macros are compiled again, which tells nothing about the work.
        let last = last.split_once('\n').filter(|l| l.0 == version()).map_or("", |l| l.1);
        let Some(mut changed) = self.different(last).filter(|c| !c.is_empty()) else { return false };
        // Work goes back and forth between crates.
        let before = self.made().filter(|m| self.different(&m.2).is_some()).map(|m| m.1).unwrap_or_default();
        changed.extend(before.split(',').filter(|b| self.parts.iter().any(|p| p.hash == *b)));
        let open = self.with_users(changed);
        let refused = std::fs::read_to_string(self.dir.join("refused")).is_ok_and(|r| r == refusal(&open));
        // With `FTLR_KEEP` the records are for people.
        let wanted = std::env::var_os("FTLR_KEEP").is_some();
        !refused && !wanted && has_room(&self.dir) && has_place(&self.dir) && self.start(records, &open).is_some()
    }
    /// Starts the process that makes the image, which nobody waits for.
    fn start(&self, records: &Path, open: &str) -> Option<()> {
        // It ends with the last process that has the file open.
        let lock = home::lock(&self.dir.join("lock"), false)?;
        std::fs::write(self.dir.join("next"), self.list()).ok()?;
        let own = self.dir.join("records");
        let _ = std::fs::remove_dir_all(&own);
        std::fs::rename(records, &own).ok()?;
        let mut c = Command::new(std::env::current_exe().ok()?);
        c.arg("__keep").arg(&self.dir).args([&self.krate, open]);
        // Cargo waits until nobody has its pipes any more, and Ctrl-C is not meant for this.
        c.stdin(Stdio::from(lock)).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
        let mut p = c.spawn().ok()?;
        if waits() {
            let _ = p.wait();
        }
        Some(())
    }
}

/// For tests: whether a build ends only when the next one can go on from it.
pub fn waits() -> bool {
    std::env::var_os("FTLR_WAIT").is_some()
}

unsafe extern "C" {
    fn nice(more: c_int) -> c_int;
    fn statvfs(path: *const c_char, out: *mut [u64; 32]) -> c_int;
}

/// Whether there is enough memory, and space on the disk.
fn has_room(dir: &Path) -> bool {
    let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else { return false };
    let mut s = [0; 32];
    // SAFETY: a string that ends, and more room than the struct takes.
    let free = if unsafe { statvfs(path.as_ptr(), &mut s) } == 0 { s[4].saturating_mul(s[1]) >> 30 } else { 0 };
    // Tests are to do the same everywhere.
    waits() || free >= FREE_ON_DISK && home::memory("MemAvailable:").is_some_and(|gb| gb as u64 >= FREE)
}

/// The process in the background: `cargo-ftlr __keep DIR CRATE OPEN`
pub fn keep(args: &[String]) {
    let [dir, krate, open] = args else { return };
    // SAFETY: only changes how much of the processors this process gets.
    unsafe { nice(10) };
    let dir = Path::new(dir);
    let records = dir.join("records");
    // One at a time, as this is not to slow down anything else.
    let _turn = home::lock(&home::dir().join("kept.turn"), true);
    if has_place(dir) && has_room(dir) {
        make(dir, &records, krate, open);
    }
    let _ = std::fs::remove_dir_all(&records);
}

fn make(dir: &Path, records: &Path, krate: &str, open: &str) -> bool {
    let Ok(list) = std::fs::read_to_string(dir.join("next")) else { return false };
    // Another name each time: a build that has read the old list must not find this one.
    let mut h = std::hash::DefaultHasher::new();
    (&list, open, std::time::SystemTime::now(), std::process::id()).hash(&mut h);
    let name = format!("image-{:016x}", h.finish());
    let image = dir.join(&name);
    let mut c = Command::new(home::ftlr());
    c.arg(home::dir().join("library")).arg("--keep").arg(home::image()).arg(records).args([krate, open]).arg(&image);
    c.env("FTL_STRICT", "1").stdin(Stdio::null());
    if std::env::var_os("FTL_MEMORY").is_none() {
        // Larger programs are not kept.
        c.env("FTL_MEMORY", FREE.to_string());
    }
    let mut good = c.status().is_ok_and(|s| s.success());
    if good {
        let next = dir.join("next");
        let text = format!("{} {name} {open}\n{list}", version());
        good = std::fs::write(&next, text).and_then(|()| std::fs::rename(&next, dir.join("made"))).is_ok();
    } else {
        let _ = std::fs::write(dir.join("refused"), refusal(open));
    }
    remove_images(dir, if good { &name } else { "" });
    if good {
        only_some(dir);
    }
    good
}

/// Removes all images of a program but one. Whoever reads another one now goes on with it.
fn remove_images(dir: &Path, but: &str) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("image-") && name != but {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The programs that have an image, each with the time since it was made or used.
fn kept() -> Vec<(PathBuf, Duration)> {
    let list = std::fs::read_to_string(home::dir().join("kept")).unwrap_or_default();
    let age = |p: PathBuf| std::fs::metadata(p).ok()?.modified().ok().map(|t| t.elapsed().unwrap_or_default());
    let one = |l: &str| {
        let dir = PathBuf::from(l);
        let made = age(dir.join("made"))?;
        Some((dir.clone(), age(dir.join("used")).map_or(made, |u| u.min(made))))
    };
    list.lines().filter_map(one).collect()
}

/// Whether a program may have an image, too.
fn has_place(dir: &Path) -> bool {
    let all = kept();
    all.len() < most() || all.iter().any(|(d, unused)| d == dir || *unused > UNUSED)
}

/// Notes that a program has an image, and removes those that were not used for the longest time.
fn only_some(dir: &Path) {
    let mut all = kept();
    all.retain(|a| a.0 != dir);
    all.sort_by_key(|a| a.1);
    for (old, _) in all.drain(all.len().min(most().saturating_sub(1))..) {
        let _ = std::fs::remove_file(old.join("made"));
        remove_images(&old, "");
    }
    all.push((dir.into(), Duration::ZERO));
    let _ = std::fs::write(home::dir().join("kept"), all.iter().map(|a| format!("{}\n", a.0.display())).collect::<String>());
}
