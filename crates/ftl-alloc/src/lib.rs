//! An allocator for programs that run once and exit. Memory comes from one large mapping that asks
//! for huge pages, sizes are rounded up to one of four per power of two, and each thread keeps what
//! it frees in a list per size. Only large blocks are given back to the system.

use std::alloc::{GlobalAlloc, Layout};
use std::cell::UnsafeCell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub mod image;

pub struct Alloc;

const SPACE: usize = 1 << 38;
const HUGE: usize = 1 << 21;
/// What a thread takes from the mapping at a time.
const CHUNK: usize = 4 * HUGE;
/// The number of sizes that blocks have, see `class`.
const LISTS: usize = 176;
/// Blocks of this size are given back when they are free.
const LARGE: usize = 4 * HUGE;

unsafe extern "C" {
    fn mmap(at: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    fn write(fd: i32, text: *const std::ffi::c_void, len: usize) -> isize;
    fn _exit(code: i32) -> !;
    fn open(path: *const std::ffi::c_char, flags: i32, ...) -> i32;
    fn read(fd: i32, to: *mut std::ffi::c_void, len: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn madvise(at: *mut u8, len: usize, advice: i32) -> i32;
    fn mremap(from: *mut u8, len: usize, new_len: usize, flags: i32, to: *mut u8) -> *mut u8;
}

/// 0 until the space is mapped, 1 while it is being mapped, and then where its free part starts.
static NEXT: AtomicUsize = AtomicUsize::new(0);
static END: AtomicUsize = AtomicUsize::new(0);
/// The end of the image that this run started from; 0 without one. An image is at a lower address
/// than what the system gives.
static IMAGE: AtomicUsize = AtomicUsize::new(0);

/// The memory in use without the image, and how much that may be.
static TAKEN: AtomicUsize = AtomicUsize::new(0);
static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);
/// What was given to `limit`, while `LIMIT` is when to look again.
static MAY: AtomicUsize = AtomicUsize::new(usize::MAX);
/// Without a limit: how much more is taken before looking again whether the system has enough.
const STEP: usize = 256 << 20;

/// Ends the program with an error when it needs more than this, before the system has to stop
/// something, which may be another program. `None` stands for what the system has left at any time.
pub fn limit(bytes: Option<usize>) {
    MAY.store(bytes.unwrap_or(usize::MAX), Ordering::Relaxed);
    LIMIT.store(bytes.unwrap_or(STEP), Ordering::Relaxed);
}
/// Whether the system can give another `STEP` and has something left for others then.
fn has_more() -> bool {
    let [Some(all), Some(free), swap] = system() else { return true };
    // With all of the swap in use, the system would hardly react any more.
    free + swap.unwrap_or(0) / 2 > STEP + all / 20
}
/// The memory that the system can give without using its swap space.
pub fn available() -> Option<usize> {
    system()[1]
}
/// All memory of the system, what is available of it, and what is free of the swap space.
fn system() -> [Option<usize>; 3] {
    let mut text = [0u8; 4096];
    // SAFETY: reads a file into the buffer, whose length is given.
    let n = unsafe {
        let f = open(c"/proc/meminfo".as_ptr(), 0);
        let n = read(f, text.as_mut_ptr().cast(), text.len());
        close(f);
        n.max(0) as usize
    };
    // `MemAvailable:   12345 kB`
    let of = |name: &[u8]| {
        let line = text[..n].split(|&b| b == b'\n').find_map(|l| l.strip_prefix(name))?;
        Some(line.iter().filter(|b| b.is_ascii_digit()).fold(0usize, |a, b| a * 10 + (b - b'0') as usize) << 10)
    };
    [of(b"MemTotal:"), of(b"MemAvailable:"), of(b"SwapFree:")]
}
/// The memory of the process that the system holds.
pub fn resident() -> usize {
    let mut text = [0u8; 128];
    // SAFETY: reads a file into the buffer, whose length is given.
    let n = unsafe {
        let f = open(c"/proc/self/statm".as_ptr(), 0);
        let n = read(f, text.as_mut_ptr().cast(), text.len());
        close(f);
        n.max(0) as usize
    };
    // Pages in all, resident, and shared with files, as the untouched image is.
    let mut words = text[..n].split(|&b| b == b' ').skip(1).map(|w| w.iter().filter(|b| b.is_ascii_digit()).fold(0usize, |a, b| a * 10 + (b - b'0') as usize));
    words.next().unwrap_or(0).saturating_sub(words.next().unwrap_or(0)) << 12
}
/// From here on this thread takes memory that nothing else is in.
pub fn mark() -> Mark {
    LOCAL.with(|x| {
        // SAFETY: only this thread uses it, and nothing here allocates.
        let x = unsafe { &mut *x.get() };
        (x.at, x.end, x.free) = (0, 0, [null_mut(); LISTS]);
    });
    Mark(NEXT.load(Ordering::Acquire))
}
/// Where a part of the memory starts.
pub struct Mark(usize);

impl Mark {
    /// Gives all memory back to the system that was taken since the mark, except what `keep` makes.
    ///
    /// # Safety
    /// Nothing may be used any more that was allocated since then, by any thread, and is not in what
    /// `keep` returns, which has to be a copy: nothing in it may refer to what was there before.
    pub unsafe fn release<T>(self, keep: impl FnOnce() -> T) -> T {
        let to = mark().0;
        let kept = keep();
        if self.0 >= HUGE && to > self.0 {
            // SAFETY: whole pages of the mapping, which nobody uses as the caller says. They read as
            // zeros from now on.
            unsafe { madvise(self.0 as *mut u8, to - self.0, 4) };
            TAKEN.store(resident(), Ordering::Relaxed);
            let may = MAY.load(Ordering::Relaxed);
            LIMIT.store(if may == usize::MAX { TAKEN.load(Ordering::Relaxed) + STEP } else { may }, Ordering::Relaxed);
        }
        kept
    }
}
#[cold]
fn too_much() -> ! {
    let text: &[u8] = if MAY.load(Ordering::Relaxed) == usize::MAX {
        b"error: ftlr needs more memory than this computer has left (FTL_MEMORY=n lets it take n GB in any case)\n"
    } else {
        b"error: ftlr needs more memory than it may use (FTL_MEMORY, in GB)\n"
    };
    // SAFETY: these write constant text and end the process, and do not allocate.
    unsafe {
        write(2, text.as_ptr().cast(), text.len());
        _exit(3)
    }
}

#[repr(C)]
struct Local {
    at: usize,
    end: usize,
    free: [*mut u8; LISTS],
}
thread_local! {
    static LOCAL: UnsafeCell<Local> = const { UnsafeCell::new(Local { at: 0, end: 0, free: [null_mut(); LISTS] }) };
}

/// What threads leave for others: per size the starts of lists, and parts of the mapping.
struct Pool {
    lists: [([*mut u8; LEFT], usize); LISTS],
    rests: ([(usize, usize); LEFT], usize),
    /// All that threads had as they ended.
    whole: ([Local; LEFT], usize),
}
const LEFT: usize = 32;
struct Shared(UnsafeCell<Pool>, AtomicBool);
// SAFETY: used only through `with`, by one thread at a time.
unsafe impl Sync for Shared {}
static POOL: Shared = Shared(
    UnsafeCell::new(Pool {
        lists: [([null_mut(); LEFT], 0); LISTS],
        rests: ([(0, 0); LEFT], 0),
        whole: ([const { Local { at: 0, end: 0, free: [null_mut(); LISTS] } }; LEFT], 0),
    }),
    AtomicBool::new(false),
);
/// Whether a thread left something, so that programs without threads do not look.
static LEFT_ANY: AtomicBool = AtomicBool::new(false);

impl Shared {
    fn with<T>(&self, f: impl FnOnce(&mut Pool) -> T) -> T {
        while self.1.swap(true, Ordering::Acquire) {
            std::hint::spin_loop();
        }
        // SAFETY: the flag says that no one else is here, and `f` does not allocate.
        let x = f(unsafe { &mut *self.0.get() });
        self.1.store(false, Ordering::Release);
        x
    }
}
/// For a new thread: takes over what one had that has ended, which is likely to be in a cache still.
pub fn arrive() {
    LOCAL.with(|x| {
        // SAFETY: only this thread uses it, and nothing here allocates.
        let x = unsafe { &mut *x.get() };
        POOL.with(|p| {
            if p.whole.1 > 0 {
                p.whole.1 -= 1;
                std::mem::swap(x, &mut p.whole.0[p.whole.1]);
                let rest = &mut p.whole.0[p.whole.1];
                // What it took as it started.
                if rest.end - rest.at > HUGE && p.rests.1 < LEFT {
                    p.rests.0[p.rests.1] = (rest.at, rest.end);
                    p.rests.1 += 1;
                }
                (rest.at, rest.end, rest.free) = (0, 0, [null_mut(); LISTS]);
            }
        });
    });
}
/// Leaves everything that this thread has for the next one that arrives, as it ends.
pub fn depart() {
    LOCAL.with(|x| {
        // SAFETY: as above.
        let x = unsafe { &mut *x.get() };
        POOL.with(|p| {
            if p.whole.1 < LEFT {
                std::mem::swap(x, &mut p.whole.0[p.whole.1]);
                p.whole.1 += 1;
            }
        });
    });
}
/// Leaves what this thread has freed to others, as it will need less than that.
pub fn leave() {
    LOCAL.with(|x| {
        // SAFETY: only this thread uses it, and nothing here allocates.
        let x = unsafe { &mut *x.get() };
        POOL.with(|p| {
            for (list, (lists, n)) in x.free.iter_mut().zip(&mut p.lists) {
                let first = std::mem::replace(list, null_mut());
                if first.is_null() {
                    continue;
                }
                if *n < LEFT {
                    lists[*n] = first;
                    *n += 1;
                    continue;
                }
                // SAFETY: each free block starts with the next one, or null.
                unsafe {
                    let mut last = first as *mut *mut u8;
                    while !(*last).is_null() {
                        last = *last as *mut *mut u8;
                    }
                    *last = std::mem::replace(&mut lists[*n - 1], first);
                }
            }
            if x.end - x.at > HUGE && p.rests.1 < LEFT {
                p.rests.0[p.rests.1] = (x.at, x.end);
                p.rests.1 += 1;
                (x.at, x.end) = (0, 0);
            }
        });
    });
    LEFT_ANY.store(true, Ordering::Release);
}

fn count(n: usize) {
    let taken = TAKEN.fetch_add(n, Ordering::Relaxed) + n;
    let limit = LIMIT.load(Ordering::Relaxed);
    if taken > limit {
        // Of large blocks a part may never have been touched.
        let (used, may) = (resident(), MAY.load(Ordering::Relaxed));
        if may == usize::MAX {
            if !has_more() {
                too_much();
            }
            LIMIT.store(taken + STEP, Ordering::Relaxed);
            return;
        }
        if used >= may {
            too_much();
        }
        LIMIT.store(taken + (may - used), Ordering::Relaxed);
    }
}

/// Takes `n` bytes, a multiple of `HUGE`, from the mapping; 0 if there is no more.
fn take(n: usize) -> usize {
    if NEXT.load(Ordering::Acquire) < 2 {
        if NEXT.compare_exchange(0, 1, Ordering::Acquire, Ordering::Acquire).is_ok() {
            // SAFETY: a new private mapping (read and write; no swap reserved for it).
            let p = unsafe { mmap(null_mut(), SPACE, 3, 0x4022, -1, 0) } as usize;
            if p == usize::MAX {
                NEXT.store(0, Ordering::Release);
                return 0;
            }
            // SAFETY: the mapping made above. Without huge pages it works too.
            unsafe { madvise(p as *mut u8, SPACE, 14) };
            END.store(p + SPACE, Ordering::Relaxed);
            NEXT.store(p.next_multiple_of(HUGE), Ordering::Release);
        }
        while NEXT.load(Ordering::Acquire) < 2 {
            std::hint::spin_loop();
        }
    }
    count(n);
    let p = NEXT.fetch_add(n, Ordering::AcqRel);
    if p + n > END.load(Ordering::Relaxed) { 0 } else { p }
}

/// The list for blocks of a layout, and their size: 16, 32, 48, 64, 80, 96, 112, 128, 160, 192..
#[inline(always)]
fn class(l: Layout) -> (usize, usize) {
    let s = l.size().max(l.align()).max(16);
    if s <= 64 {
        let n = s.next_multiple_of(16);
        return (n / 16 - 1, n);
    }
    let of = |s: usize| {
        let e = (s - 1).ilog2() as usize;
        let step = 1 << (e - 2);
        let n = s.next_multiple_of(step);
        (4 * (e - 5) + (n - (1 << e)) / step - 1, n)
    };
    let (k, n) = of(s);
    // Whole huge pages.
    if n > CHUNK / 4 && n < LARGE { of(s.next_power_of_two()) } else { (k, n) }
}

/// The size of the blocks in a list, see `class`.
fn size_of_class(k: usize) -> usize {
    if k < 4 { (k + 1) * 16 } else { (1 << (k / 4 + 5)) + (k % 4 + 1) * (1 << (k / 4 + 3)) }
}

/// Empties all blocks that are free, before an image is made of the memory. They are not used again.
fn empty_free_blocks() {
    /// From this size on, pages are given back, which read as zeros then.
    const PAGES: usize = 1 << 14;
    let clear = |k: usize, first: *mut u8| {
        let (n, mut p) = (size_of_class(k), first);
        while !p.is_null() {
            // SAFETY: a free block starts with the next one, has the size of its class, and nobody uses it.
            unsafe {
                let next = *(p as *mut *mut u8);
                let (from, to) = ((p as usize).next_multiple_of(4096), (p as usize + n) & !4095);
                if n >= PAGES && madvise(from as *mut u8, to - from, 4) == 0 {
                    p.write_bytes(0, from - p as usize);
                    (to as *mut u8).write_bytes(0, p as usize + n - to);
                } else {
                    p.write_bytes(0, n);
                }
                p = next;
            }
        }
    };
    // SAFETY: only this thread uses it, and nothing here allocates.
    let mut free = LOCAL.with(|x| std::mem::replace(unsafe { &mut (*x.get()).free }, [null_mut(); LISTS]));
    free.iter_mut().enumerate().for_each(|(k, p)| clear(k, std::mem::replace(p, null_mut())));
    POOL.with(|p| {
        for (k, (lists, n)) in p.lists.iter_mut().enumerate() {
            lists[..std::mem::take(n)].iter().for_each(|&p| clear(k, p));
        }
        let whole = std::mem::take(&mut p.whole.1);
        p.whole.0[..whole].iter_mut().for_each(|l| l.free.iter_mut().enumerate().for_each(|(k, p)| clear(k, std::mem::replace(p, null_mut()))));
    });
}

// SAFETY: blocks are disjoint parts of a private mapping, with the size and alignment of their
// class, and are given out again only after they were freed. A thread uses only its own lists.
unsafe impl GlobalAlloc for Alloc {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let (k, n) = class(l);
        LOCAL.with(|x| {
            // SAFETY: this does not call anything that allocates.
            let x = unsafe { &mut *x.get() };
            let p = x.free[k];
            // Few things need more than 16, which all blocks have.
            if !p.is_null() && (l.align() <= 16 || (p as usize).is_multiple_of(l.align())) {
                // SAFETY: a free block starts with the next one.
                x.free[k] = unsafe { *(p as *mut *mut u8) };
                if n >= LARGE {
                    count(n);
                }
                return p;
            }
            let mut p = x.at.next_multiple_of(l.align().max(16));
            let fits = |x: &Local, p: usize| n < CHUNK / 4 && p + n <= x.end;
            if !fits(x, p) && l.align() <= 16 && LEFT_ANY.load(Ordering::Acquire) {
                let left = POOL.with(|p| {
                    let (lists, many) = &mut p.lists[k];
                    if *many > 0 {
                        *many -= 1;
                        return Some(lists[*many]);
                    }
                    if n < CHUNK / 4 && p.rests.1 > 0 {
                        p.rests.1 -= 1;
                        (x.at, x.end) = p.rests.0[p.rests.1];
                    }
                    None
                });
                if let Some(p) = left {
                    // SAFETY: a free block starts with the next one.
                    x.free[k] = unsafe { *(p as *mut *mut u8) };
                    if n >= LARGE {
                        count(n);
                    }
                    return p;
                }
                p = x.at.next_multiple_of(16);
            }
            if n >= CHUNK / 4 {
                // Aligned like its size only up to huge pages, which is more than anything asks for.
                return if l.align() > HUGE { null_mut() } else { take(n) as *mut u8 };
            }
            if !fits(x, p) {
                p = take(CHUNK);
                if p == 0 {
                    return null_mut();
                }
                x.end = p + CHUNK;
            }
            x.at = p + n;
            p as *mut u8
        })
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // To note a block of the image as free would copy its page.
        if (p as usize) < IMAGE.load(Ordering::Relaxed) {
            return;
        }
        let (k, n) = class(l);
        if n >= LARGE {
            // SAFETY: the block is ours again, and made of whole pages. It reads as zeros from now on.
            unsafe { madvise(p, n, 4) };
            TAKEN.fetch_sub(n, Ordering::Relaxed);
        }
        LOCAL.with(|x| {
            // SAFETY: as above; the block is ours again and at least 16 bytes long.
            unsafe {
                let x = &mut *x.get();
                *(p as *mut *mut u8) = x.free[k];
                x.free[k] = p;
            }
        })
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller promises a valid size.
        let new = unsafe { Layout::from_size_align_unchecked(size, l.align()) };
        if class(new) == class(l) {
            return p;
        }
        // SAFETY: two different blocks, each large enough.
        unsafe {
            let q = self.alloc(new);
            // Moves the pages instead of what is in them.
            if !q.is_null() && class(l).1 >= LARGE && p as usize >= IMAGE.load(Ordering::Relaxed) && size > l.size() {
                let n = class(l).1;
                // `MREMAP_MAYMOVE | MREMAP_FIXED | MREMAP_DONTUNMAP`: the old place stays, and is empty.
                if mremap(p, n, n, 7, q) == q {
                    self.dealloc(p, l);
                    return q;
                }
            }
            if !q.is_null() {
                std::ptr::copy_nonoverlapping(p, q, l.size().min(size));
                self.dealloc(p, l);
            }
            q
        }
    }
}

/// The bytes that a list has room for.
pub fn of_vec<T>(v: &Vec<T>) -> usize {
    v.capacity() * size_of::<T>()
}
/// The same for a map, without what its values refer to.
pub fn of_map<K, V, S>(m: &std::collections::HashMap<K, V, S>) -> usize {
    m.capacity() * 8 / 7 * (size_of::<(K, V)>() + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_of_classes() {
        for s in (1..100_000).chain([1 << 20, (1 << 21) + 1, 5 << 21]) {
            let (k, n) = class(Layout::from_size_align(s, 1).unwrap());
            assert!(n >= s && size_of_class(k) == n, "{s}: list {k} has {} and not {n}", size_of_class(k));
        }
    }
}
