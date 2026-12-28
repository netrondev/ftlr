//! Builds after a change.
//!
//! At the end of a build the compiler splits off a process that writes all of its memory to a file, an image (see
//! `FTL_KEEP` in `ftlr.rs`), and a list next to it tells which crates it has. The next build goes on from there: only
//! crates that are different now or new, and those that use them, are compiled. It leaves an image too if the
//! old one has less and less in common with what is worked on.
//!
//! Cargo decides whether that is done: `incremental = false` in a profile, or `CARGO_INCREMENTAL=0`, turns
//! it off, and it is off for `--release`.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char, c_int};
use std::hash::{Hash, Hasher};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::home;

/// How long an image stays when there are too many, for those of one package not to push out each other.
const UNUSED: Duration = Duration::from_secs(600);
/// GB that have to be free on the disk, so that it is not filled up.
const FREE_ON_DISK: u64 = 10;
/// How much later than a change the time of a file may be, as the system does not look at the clock each time.
const LATE: Duration = Duration::from_millis(20);

/// One crate of a program.
pub struct Part {
    pub hash: String,
    /// The hashes of the crates that it uses.
    pub externs: Vec<String>,
    /// Changes with whatever the crate is made of.
    pub stamp: String,
    /// Whether it is one that nobody works on, such as those from crates.io.
    pub is_fixed: bool,
}

pub struct Kept {
    /// In the directory for incremental builds that cargo names.
    dir: PathBuf,
    parts: Vec<Part>,
    /// What the last build told about files and variables.
    uses: Vec<Use>,
    /// When this build began.
    start: SystemTime,
}

/// Something outside of a crate's own directory that it depends on.
pub enum Use {
    /// By the hash of the crate.
    File(String, PathBuf),
    Variable(String, String),
}

/// An image that a build can go on from.
pub struct Found {
    pub image: PathBuf,
    /// The hashes of the crates that have to be compiled, with commas between them.
    pub open: String,
}

/// How many programs are kept, in all packages.
pub fn most() -> usize {
    std::env::var("FTLR_KEPT").ok().and_then(|n| n.parse().ok()).unwrap_or(4)
}

/// Changes with a file.
fn about(p: &Path) -> Option<(&Path, u64, Option<SystemTime>)> {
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

/// The crates of a build by their hashes: the stamp, and whether others have found functions of it by their names.
type Parts = HashMap<String, (String, bool)>;

/// Reads what `Kept::list` gives, if it is from this version.
fn read_list(file: &Path) -> Option<Parts> {
    let text = std::fs::read_to_string(file).ok()?;
    let (first, list) = text.split_once('\n')?;
    let one = |l: &str| {
        let mut words = l.split(' ');
        Some((words.next()?.to_string(), (words.next()?.to_string(), words.next().is_some())))
    };
    (first == version()).then(|| list.lines().filter_map(one).collect())
}

/// The images in a directory, the newest first, by their lists. One may be on its way.
fn images(dir: &Path) -> Vec<PathBuf> {
    let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let mut all: Vec<(SystemTime, PathBuf)> = files.filter(|p| p.extension().is_some_and(|e| e == "list")).map(|p| (time(&p), p)).collect();
    all.sort();
    all.into_iter().rev().map(|(_, p)| p.with_extension("")).collect()
}
/// Removes all images of a program but one, with all that belongs to them. Whoever reads another one now goes on with it.
fn remove_images(dir: &Path, but: Option<&Path>) {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().split('.').next().unwrap().to_string()).unwrap_or_default();
    let but = but.map(name);
    for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        if name(&p).starts_with("image-") && Some(name(&p)) != but {
            let _ = std::fs::remove_file(&p);
        }
    }
}

impl Kept {
    pub fn new(dir: PathBuf, mut parts: Vec<Part>, start: SystemTime) -> Kept {
        parts.sort_by(|a, b| a.hash.cmp(&b.hash));
        let read = |l: &str| match l.splitn(3, ' ').collect::<Vec<_>>()[..] {
            ["read", h, p] => Some(Use::File(h.into(), p.into())),
            ["asked", h, n] => Some(Use::Variable(h.into(), n.into())),
            _ => None,
        };
        let uses = std::fs::read_to_string(dir.join("uses")).unwrap_or_default().lines().filter_map(read).collect();
        Kept { dir, parts, uses, start }
    }
    /// The stamp of each crate, with what it uses.
    fn stamps(&self, uses: &[Use]) -> Vec<String> {
        let mut more: HashMap<&str, std::hash::DefaultHasher> = HashMap::new();
        for u in uses {
            match u {
                Use::File(of, f) => {
                    let h = more.entry(of).or_default();
                    let what = about(f);
                    what.hash(h);
                    // The compiler may have seen it as it was before that.
                    if what.and_then(|w| w.2).is_some_and(|t| t + LATE >= self.start) {
                        self.start.hash(h);
                    }
                }
                Use::Variable(of, n) => (n, std::env::var_os(n)).hash(more.entry(of).or_default()),
            }
        }
        let one = |p: &Part| format!("{}-{:016x}", p.stamp, more.get(&*p.hash).cloned().unwrap_or_default().finish());
        self.parts.iter().map(one).collect()
    }
    fn list(&self, stamps: &[String], lent: &HashSet<String>) -> String {
        let one = |(p, s): (&Part, &String)| format!("{} {s}{}\n", p.hash, if lent.contains(&p.hash) { " lent" } else { "" });
        format!("{}\n{}", version(), self.parts.iter().zip(stamps).map(one).collect::<String>())
    }
    /// The hashes of the crates that are not as in a list, and of those that use them.
    fn stale(&self, stamps: &[String], list: &Parts) -> HashSet<&str> {
        let is_same = |p: &Part, s: &String| list.get(&p.hash).is_some_and(|l| l.0 == *s);
        let mut all: HashSet<&str> = self.parts.iter().zip(stamps).filter(|(p, s)| !is_same(p, s)).map(|(p, _)| &*p.hash).collect();
        loop {
            let more: Vec<&str> =
                self.parts.iter().filter(|p| !all.contains(&*p.hash) && p.externs.iter().any(|e| all.contains(&**e))).map(|p| &*p.hash).collect();
            if more.is_empty() {
                return all;
            }
            all.extend(more);
        }
    }
    /// The image to go on from, and where a new one goes if that helps the builds to come.
    pub fn find(&self) -> (Option<Found>, Option<PathBuf>) {
        let stamps = self.stamps(&self.uses);
        let own = images(&self.dir);
        // Its process may still write it, which takes less time than to do without.
        if let Some(first) = own.first().filter(|i| !i.exists()) {
            drop(home::lock(&first.with_extension("lock"), true));
        }
        let mut best: Option<(usize, PathBuf, HashSet<&str>)> = None;
        // Other programs, and this one with other dependencies, share many crates.
        let others = self.dir.parent().and_then(|p| std::fs::read_dir(p).ok()).into_iter().flatten().flatten().map(|e| e.path());
        let others: Vec<PathBuf> = others.filter(|d| *d != self.dir).flat_map(|d| images(&d)).collect();
        for i in own.iter().chain(&others) {
            let Some(list) = i.exists().then(|| read_list(&i.with_extension("list"))).flatten() else { continue };
            let open = self.stale(&stamps, &list);
            // Others in the image would go on to use what they found by its name.
            if list.iter().any(|(h, l)| l.1 && (open.contains(&**h) || !self.parts.iter().any(|p| p.hash == *h))) {
                continue;
            }
            let same = self.parts.len() - open.len();
            if best.as_ref().is_none_or(|b| same > b.0) && (same > 0 || own.contains(i)) {
                best = Some((same, i.clone(), open));
            }
        }
        remove_images(&self.dir, best.as_ref().map(|b| &*b.1));
        let is_wanted = best.as_ref().is_none_or(|(_, image, open)| {
            // What did not change since the last build will not change in the next one either.
            let now = read_list(&self.dir.join("last")).map(|l| self.stale(&stamps, &l));
            !own.contains(image)
                || now.is_none_or(|now| open.iter().any(|o| !now.contains(o)))
                || self.parts.iter().any(|p| p.is_fixed && open.contains(&*p.hash))
        });
        let found = best.map(|(_, image, open)| {
            let _ = std::fs::write(image.parent().unwrap().join("used"), "");
            Found { image, open: open.into_iter().collect::<Vec<_>>().join(",") }
        });
        (found, if is_wanted { self.place() } else { None })
    }
    /// The same if what there is does not work: a new one takes its place.
    pub fn start_over(&self) -> (Option<Found>, Option<PathBuf>) {
        remove_images(&self.dir, None);
        (None, self.place())
    }
    /// The name of a new image, if there is room for one.
    fn place(&self) -> Option<PathBuf> {
        std::fs::create_dir_all(&self.dir).ok()?;
        let mut h = std::hash::DefaultHasher::new();
        (self.start, std::process::id()).hash(&mut h);
        (has_room(&self.dir) && has_place(&self.dir)).then(|| self.dir.join(format!("image-{:016x}", h.finish())))
    }
    /// After a build. `made` is the image that it leaves, and `lent` are crates that others have found functions of.
    pub fn done(self, uses: &[Use], made: Option<&Path>, lent: &HashSet<String>) {
        let text = |u: &Use| match u {
            Use::File(h, p) => format!("read {h} {}\n", p.display()),
            Use::Variable(h, n) => format!("asked {h} {n}\n"),
        };
        let list = self.list(&self.stamps(uses), lent);
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.dir.join("uses"), uses.iter().map(text).collect::<String>());
        let _ = std::fs::write(self.dir.join("last"), &list);
        if let Some(image) = made {
            let _ = std::fs::write(image.with_extension("list"), list);
            only_some(&self.dir);
            if waits() {
                drop(home::lock(&image.with_extension("lock"), true));
            }
        }
    }
}

/// For tests: whether a build ends only when the next one can go on from it.
pub fn waits() -> bool {
    std::env::var_os("FTLR_WAIT").is_some()
}

unsafe extern "C" {
    fn statvfs(path: *const c_char, out: *mut [u64; 32]) -> c_int;
}

/// Whether there is enough space on the disk.
fn has_room(dir: &Path) -> bool {
    let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else { return false };
    let mut s = [0; 32];
    // SAFETY: a string that ends, and more room than the struct takes.
    let free = if unsafe { statvfs(path.as_ptr(), &mut s) } == 0 { s[4].saturating_mul(s[1]) >> 30 } else { 0 };
    // Tests are to do the same everywhere.
    waits() || free >= FREE_ON_DISK
}

/// The programs that have an image, each with the time since it was made or used.
fn kept() -> Vec<(PathBuf, Duration)> {
    let list = std::fs::read_to_string(home::dir().join("kept")).unwrap_or_default();
    let age = |p: PathBuf| std::fs::metadata(p).ok()?.modified().ok().map(|t| t.elapsed().unwrap_or_default());
    let one = |l: &str| {
        let dir = PathBuf::from(l);
        let made = age(images(&dir).first()?.with_extension("list"))?;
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
        remove_images(&old, None);
    }
    all.push((dir.into(), Duration::ZERO));
    let _ = std::fs::write(home::dir().join("kept"), all.iter().map(|a| format!("{}\n", a.0.display())).collect::<String>());
}
