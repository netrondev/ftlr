//! Keeps the memory of a program in a file, to go on from there in another run (as GCC does for
//! precompiled headers).
//!
//! `begin` moves the current thread to memory at a fixed address, `save` writes all of it to a
//! file, and `load` maps that file at the same address in a later run of the same executable.
//! What is changed then is copied, a page at a time; the file stays as it is. Pointers to code and
//! constants stay valid because the executable is linked for a fixed address.

use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::atomic::Ordering;

use crate::{END, HUGE, IMAGE, LOCAL, Local, NEXT, SPACE, madvise, mmap};

const BASE: usize = 0x1000_0000_0000;
const PAGE: usize = 4096;
const _: () = assert!(size_of::<Header>() <= PAGE);
const MAGIC: u64 = u64::from_le_bytes(*b"ftlimg01");

/// The start of the file, and of the memory.
#[repr(C)]
struct Header {
    magic: u64,
    /// Which executable and input it is of.
    id: u64,
    /// The end of the memory that is in use.
    next: usize,
    root: usize,
    /// The parts of `HUGE` bytes that have something in them, as bits.
    used: [u64; 256],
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
    let mut f = File::create(path)?;
    let end = NEXT.load(Ordering::Acquire);
    let mut header = Header { magic: MAGIC, id, next: end, root: root as usize, used: [0; 256] };
    if (end - BASE) / HUGE > 64 * header.used.len() {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    header.used[0] = 1;
    let mut at = BASE + PAGE;
    while at < end {
        // Within one part.
        // SAFETY: all of the mapping up to `end` can be read.
        let block = unsafe { std::slice::from_raw_parts(at as *const u8, (end - at).min(16 * PAGE).min((at + 1).next_multiple_of(HUGE) - at)) };
        // Pages without anything take no space.
        if block.iter().any(|&b| b != 0) {
            f.seek(SeekFrom::Start((at - BASE) as u64))?;
            f.write_all(block)?;
            let k = (at - BASE) / HUGE;
            header.used[k / 64] |= 1 << (k % 64);
        }
        at += block.len();
    }
    f.rewind()?;
    // SAFETY: a plain structure without gaps, all of it numbers.
    f.write_all(unsafe { std::slice::from_raw_parts(&raw const header as *const u8, size_of::<Header>()) })?;
    f.set_len((end - BASE) as u64)
}

/// Goes on with a saved image, if it is there and has this `id`.
///
/// # Safety
/// The file must be from `save` in the same executable, which `id` has to make sure, and what
/// `root` was must be what the caller takes it for.
pub unsafe fn load(path: &Path, id: u64) -> Option<*mut u8> {
    use std::io::Read;
    let mut f = File::open(path).ok()?;
    let mut start = [0u8; size_of::<Header>()];
    f.read_exact(&mut start).ok()?;
    // SAFETY: a plain structure with room for any bits.
    let h: Header = unsafe { std::ptr::read_unaligned(start.as_ptr() as *const Header) };
    if h.magic != MAGIC || h.id != id || f.metadata().ok()?.len() != (h.next - BASE) as u64 || !reserve() {
        return None;
    }
    // SAFETY: the mapping made above. What the file does not cover gets huge pages if there are any.
    unsafe { madvise(BASE as *mut u8, SPACE, 14) };
    let parts = (h.next - BASE) / HUGE;
    let hot = std::fs::read(beside(path)).ok().filter(|b| b.len() == 8 + parts && b[..8] == id.to_le_bytes());
    let is_hot = |k: usize| hot.as_ref().is_some_and(|b| b[8 + k] != 0);
    let is_used = |k: usize| h.used[k / 64] >> (k % 64) & 1 != 0 && !is_hot(k);
    if hot.is_some() {
        for k in (0..parts).filter(|&k| is_hot(k)) {
            // SAFETY: this part of the mapping made above is only written here.
            let to = unsafe { std::slice::from_raw_parts_mut((BASE + k * HUGE) as *mut u8, HUGE) };
            f.read_exact_at(to, (k * HUGE) as u64).ok()?;
        }
    }
    let mut k = 0;
    while k < parts {
        let from = k;
        while k < parts && is_used(k) {
            k += 1;
        }
        // MAP_PRIVATE | MAP_FIXED
        // SAFETY: replaces a part of the mapping that was just made.
        if k > from
            && unsafe { mmap((BASE + from * HUGE) as *mut u8, (k - from) * HUGE, 3, 0x12, f.as_raw_fd(), (from * HUGE) as i64) } as usize != BASE + from * HUGE
        {
            return None;
        }
        k = k.max(from + 1);
    }
    // Freed after the change below, it would be used again for something that goes into an image of this one.
    drop(hot);
    END.store(BASE + SPACE, Ordering::Relaxed);
    NEXT.store(h.next, Ordering::Release);
    IMAGE.store(h.next, Ordering::Relaxed);
    // SAFETY: nothing else has a reference to it. It starts with new memory, because what is free
    // in the image would have to be copied.
    LOCAL.with(|x| unsafe { *x.get() = Local { at: 0, end: 0, free: [null_mut(); crate::LISTS] } });
    Some(h.root as *mut u8)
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
    let map = File::open("/proc/self/pagemap")?;
    let mut out = id.to_le_bytes().to_vec();
    let mut entries = vec![0u8; HUGE / PAGE * 8];
    for k in 0..parts {
        map.read_exact_at(&mut entries, ((BASE + k * HUGE) / PAGE * 8) as u64)?;
        // Present (bit 63) and not a page of the file (bit 61): a copy.
        let copies = entries.as_chunks::<8>().0.iter().filter(|e| u64::from_le_bytes(**e) >> 61 & 0b101 == 0b100).count();
        out.push((MANY..HUGE / PAGE).contains(&copies) as u8);
    }
    std::fs::write(file, out)
}
