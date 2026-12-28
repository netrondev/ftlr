use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, VaList, c_char, c_int};
use std::sync::atomic::{AtomicUsize, Ordering};

thread_local!(static CALLS: RefCell<Vec<i64>> = const { RefCell::new(vec![]) });
static ALL: AtomicUsize = AtomicUsize::new(0);

#[unsafe(no_mangle)]
pub static foreign_version: c_int = 7;
/// C changes it.
#[unsafe(no_mangle)]
pub static mut foreign_level: c_int = 1;

unsafe extern "C" {
    fn strlen(s: *const c_char) -> usize;
}

/// Each thread has its own list.
#[unsafe(no_mangle)]
pub extern "C" fn foreign_note(n: i64) -> usize {
    ALL.fetch_add(1, Ordering::Relaxed);
    CALLS.with_borrow_mut(|c| {
        c.push(n);
        c.len()
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn foreign_threads(n: c_int) -> i64 {
    let all: Vec<_> = (0..n as i64)
        .map(|k| std::thread::spawn(move || (0..=k).map(|x| foreign_note(x) as i64).sum::<i64>()))
        .collect();
    all.into_iter().map(|t| t.join().unwrap()).sum()
}
/// A panic does not get to C.
#[unsafe(export_name = "foreign.divide")]
pub extern "C" fn divide(a: c_int, b: c_int, wrong: *mut c_int) -> c_int {
    let r = std::panic::catch_unwind(|| a / b);
    unsafe { *wrong = r.is_err() as c_int };
    r.unwrap_or(0)
}
/// # Safety
/// `text` has to be a C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn foreign_words(
    text: *const c_char,
    each: extern "C" fn(*const c_char, usize),
) -> usize {
    let mut words: BTreeMap<String, usize> = BTreeMap::new();
    let s = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    s.split_whitespace()
        .for_each(|w| *words.entry(w.to_lowercase()).or_default() += 1);
    for (w, n) in &words {
        let w = CString::new(w.as_str()).unwrap();
        each(w.as_ptr(), *n * unsafe { foreign_level } as usize);
    }
    unsafe { strlen(text) }
}
#[unsafe(no_mangle)]
pub extern "C" fn foreign_total() -> usize {
    ALL.load(Ordering::Relaxed)
}
/// Enums with data, which are a tag and a union for C: in one register, in two and in memory.
#[repr(C, u8)]
pub enum Shape {
    Empty,
    Circle(f64),
    Id(u32),
}
#[repr(C)]
pub enum Small {
    Byte(u8),
    Number(f32),
}
#[repr(u8)]
pub enum Large {
    Pair(u64, u64),
    None,
}
/// Turns each into another one.
#[unsafe(no_mangle)]
pub extern "C" fn foreign_shape(x: Shape, ask: extern "C" fn(Shape) -> Shape) -> Shape {
    match ask(x) {
        Shape::Empty => Shape::Circle(1.5),
        Shape::Circle(r) => Shape::Id((r * 2.0) as u32),
        Shape::Id(_) => Shape::Empty,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn foreign_small(x: Small) -> Small {
    match x {
        Small::Byte(b) => Small::Number(b as f32 / 2.0),
        Small::Number(n) => Small::Byte(n as u8),
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn foreign_large(x: Large) -> Large {
    match x {
        Large::Pair(a, b) if a > 0 => Large::Pair(b, a - 1),
        _ => Large::None,
    }
}
/// Two registers of different kinds.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Mixed {
    a: f64,
    b: u32,
}
extern "C" fn changed(x: Pair) -> Pair {
    Pair { a: x.b, b: x.a + 1 }
}
/// A pointer to a function, made with `as`.
#[unsafe(no_mangle)]
pub extern "C" fn foreign_pointer() -> *const () {
    changed as extern "C" fn(Pair) -> Pair as *const ()
}
/// After five integers there is room for one more, but not for both parts of `x`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn foreign_split(
    a: i64,
    b: i64,
    c: i64,
    d: i64,
    e: i64,
    x: Pair,
    f: i64,
    m: Mixed,
    n: Mixed,
    ask: extern "C" fn(i64, i64, i64, i64, i64, Pair, i64, Mixed, Mixed) -> Mixed,
) -> Mixed {
    let y = Pair {
        a: x.b + a + b + c,
        b: x.a + d + e,
    };
    let r = ask(
        e,
        d,
        c,
        b,
        a,
        y,
        f + 1,
        Mixed {
            a: m.a * 2.0,
            b: m.b + 1,
        },
        Mixed {
            a: n.a * 2.0,
            b: n.b + 1,
        },
    );
    Mixed {
        a: r.a + 0.5,
        b: r.b + 1,
    }
}
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Pair {
    a: i64,
    b: i64,
}
unsafe extern "C" {
    fn vsnprintf(to: *mut c_char, size: usize, format: *const c_char, list: VaList) -> c_int;
}
/// Adds as many structs' worth of numbers as `n` says, and then does what `snprintf` does.
/// # Safety
/// As for `snprintf`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn foreign_print(
    to: *mut c_char,
    size: usize,
    first: Mixed,
    format: *const c_char,
    mut list: ...
) -> c_int {
    let mut all = first.a;
    for _ in 0..first.b {
        all += unsafe { list.next_arg::<f64>() * f64::from(list.next_arg::<c_int>()) };
    }
    all as c_int + unsafe { vsnprintf(to, size, format, list) }
}
/// Not for C.
pub fn hidden() -> u32 {
    5
}
