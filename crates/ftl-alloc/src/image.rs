//! Keeps the memory of a program in a file, to go on from there in another run (as GCC does for
//! precompiled headers).
//!
//! `begin` moves the current thread to memory at a fixed address, `save` writes all of it to a
//! file, and `load` maps that file at the same address in a later run of the same executable.
//! What is changed then is copied, a page at a time; the file stays as it is. Pointers to code and
//! constants stay valid because the executable is linked for a fixed address.
//!
//! An image that is made after `load` refers to the one that was loaded, or that that one refers to, for
//! all parts that are still the same.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{END, HUGE, IMAGE, LOCAL, Local, NEXT, SPACE, madvise, mmap};

const BASE: usize = 0x1000_0000_0000;
const PAGE: usize = 4096;
const _: () = assert!(size_of::<Header>() <= PAGE);
const MAGIC: u64 = u64::from_le_bytes(*b"ftlimg02");
/// How many parts another image may have, in words of bits.
const BASE_WORDS: usize = 32;

/// The start of the file, and of the memory.
#[repr(C)]
struct Header {
    magic: u64,
    /// Which executable and input it is of.
    id: u64,
    /// The end of the memory that is in use.
    next: usize,
    root: usize,
    /// Tells it apart from all other images.
    made: u64,
    /// The image that it refers to, by its `made`, or 0.
    base: u64,
    /// The parts of `HUGE` bytes that have something in them, as bits.
    used: [u64; 256],
    /// The parts that are in the other image.
    in_base: [u64; BASE_WORDS],
}

/// The image that others can refer to, and which parts of the memory are from there.
static FROM: AtomicU64 = AtomicU64::new(0);
static PARTS: [AtomicU64; BASE_WORDS] = [const { AtomicU64::new(0) }; BASE_WORDS];

fn bit(words: &[u64], k: usize) -> bool {
    words.get(k / 64).is_some_and(|w| w >> (k % 64) & 1 != 0)
}

/// Tells which pages were copied from a file, or never were in one.
struct Pages(File, Vec<u8>);

impl Pages {
    fn new() -> io::Result<Pages> {
        Ok(Pages(File::open("/proc/self/pagemap")?, vec![0u8; HUGE / PAGE * 8]))
    }
    /// The number of pages in a part that are not those of the file.
    fn copied(&mut self, k: usize) -> io::Result<usize> {
        self.0.read_exact_at(&mut self.1, ((BASE + k * HUGE) / PAGE * 8) as u64)?;
        // Present (bit 63) and not a page of a file (bit 61), or in the swap space (bit 62).
        let is_copy = |e: &[u8; 8]| matches!(u64::from_le_bytes(*e) >> 61, 0b100 | 0b010 | 0b110);
        Ok(self.1.as_chunks::<8>().0.iter().filter(|e| is_copy(e)).count())
    }
}

/// Reserves the memory; false if something is there already.
fn reserve() -> bool {
    // MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE | MAP_FIXED_NOREPLACE
    // SAFETY: a new mapping, which does not replace any other.
    unsafe { mmap(BASE as *mut u8, SPACE, 3, 0x10_4022, -1, 0) as usize == BASE }
}

/// From here on, what this thread allocates goes into the image.
///
/// # Safety
/// The thread must not free anything that it allocated before, until the image is saved.
pub unsafe fn begin() -> bool {
    if !reserve() {
        return false;
    }
    // SAFETY: within the new mapping. Without huge pages it works too.
    unsafe { madvise(BASE as *mut u8, SPACE, 14) };
    END.store(BASE + SPACE, Ordering::Relaxed);
    NEXT.store(BASE + HUGE, Ordering::Release);
    LOCAL.with(|x| {
        // SAFETY: nothing else has a reference to it.
        unsafe { *x.get() = Local { at: BASE + PAGE, end: BASE + HUGE, free: [null_mut(); crate::LISTS] } }
    });
    true
}

/// Writes the memory since `begin` to a file. `root` is what `load` gives back.
pub fn save(path: &Path, id: u64, root: *mut u8) -> io::Result<()> {
    // Others see the whole file or none.
    let part = path.with_extension(format!("part{}", std::process::id()));
    let done = write(&part, id, root).and_then(|()| std::fs::rename(&part, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}
fn write(path: &Path, id: u64, root: *mut u8) -> io::Result<()> {
    let f = File::create(path)?;
    let end = NEXT.load(Ordering::Acquire);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_nanos() as u64);
    let made = (now ^ (std::process::id() as u64) << 40).max(1);
    let mut header = Header { magic: MAGIC, id, next: end, root: root as usize, made, base: 0, used: [0; 256], in_base: [0; BASE_WORDS] };
    if (end - BASE) / HUGE > 64 * header.used.len() {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    if let Ok(mut pages) = Pages::new() {
        header.base = FROM.load(Ordering::Relaxed);
        for k in 1..(end - BASE) / HUGE {
            if PARTS.get(k / 64).is_some_and(|w| w.load(Ordering::Relaxed) >> (k % 64) & 1 != 0) && pages.copied(k).is_ok_and(|n| n == 0) {
                header.in_base[k / 64] |= 1 << (k % 64);
            }
        }
    }
    header.used[0] = 1;
    crate::empty_free_blocks();
    // Pages without anything take no space.
    let is_wanted = |at: usize| {
        // SAFETY: all of the mapping up to `end` can be read.
        !bit(&header.in_base, (at - BASE) / HUGE) && unsafe { &*(at as *const [u128; PAGE / 16]) }.iter().any(|&w| w != 0)
    };
    let mut used = [0; 256];
    let mut at = BASE + PAGE;
    while at < end {
        let from = at;
        while at < end && at - from < HUGE && is_wanted(at) {
            used[(at - BASE) / HUGE / 64] |= 1 << ((at - BASE) / HUGE % 64);
            at += PAGE;
        }
        if at > from {
            // SAFETY: as above.
            f.write_all_at(unsafe { std::slice::from_raw_parts(from as *const u8, at - from) }, (from - BASE) as u64)?;
        } else {
            at += PAGE;
        }
    }
    header.used.iter_mut().zip(used).for_each(|(a, b)| *a |= b);
    // SAFETY: a plain structure without gaps, all of it numbers.
    f.write_all_at(unsafe { std::slice::from_raw_parts(&raw const header as *const u8, size_of::<Header>()) }, 0)?;
    f.set_len((end - BASE) as u64)
}

/// Goes on with a saved image, if it is there and has this `id`.
///
/// # Safety
/// The file must be from `save` in the same executable, which `id` has to make sure, and what
/// `root` was must be what the caller takes it for.
///
/// `base` is where the image is that this one may refer to.
pub unsafe fn load(path: &Path, id: u64, base: Option<&Path>) -> Option<*mut u8> {
    let (f, h) = open(path)?;
    if h.id != id || f.metadata().ok()?.len() != (h.next - BASE) as u64 {
        return None;
    }
    let of = if h.base != 0 { Some(open(base?).filter(|b| b.1.made == h.base)?.0) } else { None };
    if !reserve() {
        return None;
    }
    let is_from = |k: usize| of.is_some() && bit(&h.in_base, k);
    let file = |k: usize| of.as_ref().filter(|_| is_from(k)).unwrap_or(&f);
    // SAFETY: the mapping made above. What the file does not cover gets huge pages if there are any.
    unsafe { madvise(BASE as *mut u8, SPACE, 14) };
    let parts = (h.next - BASE) / HUGE;
    let hot = std::fs::read(beside(path)).ok().filter(|b| b.len() == 8 + parts && b[..8] == id.to_le_bytes());
    let is_hot = |k: usize| hot.as_ref().is_some_and(|b| b[8 + k] != 0);
    let is_used = |k: usize| (bit(&h.used, k) || is_from(k)) && !is_hot(k);
    if hot.is_some() {
        for k in (0..parts).filter(|&k| is_hot(k)) {
            // SAFETY: this part of the mapping made above is only written here.
            let to = unsafe { std::slice::from_raw_parts_mut((BASE + k * HUGE) as *mut u8, HUGE) };
            file(k).read_exact_at(to, (k * HUGE) as u64).ok()?;
        }
    }
    let mut k = 0;
    while k < parts {
        let from = k;
        while k < parts && is_used(k) && is_from(k) == is_from(from) {
            k += 1;
        }
        // MAP_PRIVATE | MAP_FIXED | MAP_NORESERVE: few of these pages are ever written.
        // SAFETY: replaces a part of the mapping that was just made.
        if k > from
            && unsafe { mmap((BASE + from * HUGE) as *mut u8, (k - from) * HUGE, 3, 0x4012, file(from).as_raw_fd(), (from * HUGE) as i64) } as usize
                != BASE + from * HUGE
        {
            return None;
        }
        k = k.max(from + 1);
    }
    // Freed after the change below, it would be used again for something that goes into an image of this one.
    drop(hot);
    // Parts that are not from the image of this one itself have to be in the next image.
    FROM.store(if of.is_some() { h.base } else { h.made }, Ordering::Relaxed);
    for (k, w) in PARTS.iter().enumerate() {
        w.store(if of.is_some() { h.in_base[k] } else { h.used[k] }, Ordering::Relaxed);
    }
    END.store(BASE + SPACE, Ordering::Relaxed);
    NEXT.store(h.next, Ordering::Release);
    IMAGE.store(h.next, Ordering::Relaxed);
    // SAFETY: nothing else has a reference to it. It starts with new memory, because what is free
    // in the image would have to be copied.
    LOCAL.with(|x| unsafe { *x.get() = Local { at: 0, end: 0, free: [null_mut(); crate::LISTS] } });
    Some(h.root as *mut u8)
}

fn open(path: &Path) -> Option<(File, Header)> {
    use std::io::Read;
    let mut f = File::open(path).ok()?;
    let mut start = [0u8; size_of::<Header>()];
    f.read_exact(&mut start).ok()?;
    // SAFETY: a plain structure with room for any bits.
    let h: Header = unsafe { std::ptr::read_unaligned(start.as_ptr() as *const Header) };
    (h.magic == MAGIC).then_some((f, h))
}

/// Where `learn` notes the parts of an image that are used the most.
fn beside(path: &Path) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}.hot", path.display()))
}
/// How many pages of a part have to be copied for it to be cheaper to read all of it at once.
const MANY: usize = 60;

/// Notes which parts of the image this run used a lot, unless that is known. The next `load`
/// reads those at once, into huge pages, instead of page by page when they are touched.
pub fn learn(path: &Path, id: u64) -> io::Result<()> {
    let file = beside(path);
    let start = IMAGE.load(Ordering::Relaxed);
    let parts = (start.max(BASE) - BASE) / HUGE;
    if parts == 0 || std::fs::read(&file).is_ok_and(|b| b.len() == 8 + parts && b[..8] == id.to_le_bytes()) {
        return Ok(());
    }
    let mut out = id.to_le_bytes().to_vec();
    let mut pages = Pages::new()?;
    for k in 0..parts {
        out.push((MANY..HUGE / PAGE).contains(&pages.copied(k)?) as u8);
    }
    std::fs::write(file, out)
}
