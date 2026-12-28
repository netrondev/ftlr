//! Functions with the rules of C that take any number of arguments.

use std::ffi::{CStr, VaList, c_char, c_int};

unsafe extern "C" {
    fn vsnprintf(to: *mut c_char, size: usize, format: *const c_char, list: VaList) -> c_int;
    fn snprintf(to: *mut c_char, size: usize, format: *const c_char, ...) -> c_int;
}
unsafe extern "C" fn sum(n: u32, mut list: ...) -> i64 {
    (0..n).map(|_| unsafe { list.next_arg::<i64>() }).sum()
}
/// `i` is an integer, `f` a float, `s` a text, `l` a long one.
unsafe extern "C" fn show(kinds: *const c_char, mut list: ...) -> usize {
    let mut n = 0;
    for k in unsafe { CStr::from_ptr(kinds) }.to_bytes() {
        n += 1;
        match k {
            b'i' => print!("{} ", unsafe { list.next_arg::<i32>() }),
            b'l' => print!("{} ", unsafe { list.next_arg::<u64>() }),
            b'f' => print!("{:?} ", unsafe { list.next_arg::<f64>() }),
            b's' => print!("{:?} ", unsafe {
                CStr::from_ptr(list.next_arg::<*const c_char>())
            }),
            _ => return 0,
        }
    }
    println!();
    n
}
#[unsafe(no_mangle)]
unsafe extern "C" fn format_with(size: usize, format: *const c_char, list: ...) -> c_int {
    let mut text = vec![0u8; size];
    let n = unsafe { vsnprintf(text.as_mut_ptr().cast(), size, format, list) };
    println!("{:?}", CStr::from_bytes_until_nul(&text).unwrap());
    n
}
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
struct Mixed {
    a: f64,
    b: u32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
struct Large {
    a: [u64; 5],
}
unsafe extern "C" fn structs(a: Mixed, b: Large, c: f32, d: u8, e: Mixed, mut list: ...) -> Large {
    println!("{a:?} {b:?} {c} {d} {e:?}");
    let mut out = b;
    out.a
        .iter_mut()
        .for_each(|x| *x += unsafe { list.next_arg::<u64>() });
    println!("{}", unsafe { list.next_arg::<f64>() });
    out
}
unsafe extern "C" fn many(
    a: i64,
    b: i64,
    c: i64,
    d: i64,
    e: i64,
    f: i64,
    g: i64,
    m: Mixed,
    mut list: ...
) -> Mixed {
    println!("{a} {b} {c} {d} {e} {f} {g} {m:?}");
    Mixed {
        a: unsafe { list.next_arg() },
        b: unsafe { list.next_arg() },
    }
}
unsafe extern "C" fn twice(n: usize, mut list: ...) -> Vec<(i32, f64)> {
    let mut other = list.clone();
    let mut all = vec![];
    for _ in 0..n {
        all.push(unsafe { (list.next_arg(), list.next_arg()) });
    }
    let first = unsafe { other.next_arg::<i32>() };
    drop(other);
    all.push((first, 0.0));
    all
}
unsafe fn inner(list: &mut VaList<'_>) -> i32 {
    unsafe { list.next_arg::<i32>() - list.next_arg::<i32>() }
}
unsafe extern "C" fn outer(_: ...) -> i32 {
    7
}
struct Counter(i32);
impl Counter {
    unsafe extern "C" fn add(&mut self, n: c_int, mut list: ...) -> &mut Self {
        for _ in 0..n {
            self.0 += unsafe { inner(&mut list) };
        }
        self
    }
}
trait Make {
    unsafe extern "C" fn make(list: ...) -> Self;
}
impl Make for u32 {
    unsafe extern "C" fn make(mut list: ...) -> u32 {
        unsafe { list.next_arg() }
    }
}
impl Make for String {
    unsafe extern "C" fn make(mut list: ...) -> String {
        unsafe { CStr::from_ptr(list.next_arg()) }
            .to_string_lossy()
            .into_owned()
    }
}
unsafe fn made<T: Make>(x: u32, s: &CStr) -> (T, u32) {
    unsafe { (T::make(s.as_ptr()), u32::make(x)) }
}

fn main() {
    unsafe {
        println!("{} {}", sum(0), sum(3, 1i64, 2i64, -9i64));
        println!(
            "{}",
            sum(
                12, 1i64, 2i64, 3i64, 4i64, 5i64, 6i64, 7i64, 8i64, 9i64, 10i64, 11i64, 12i64
            )
        );
        show(
            c"ifslfif".as_ptr(),
            1,
            2.5f64,
            c"three".as_ptr(),
            4u64,
            -5.0f64,
            6,
            7.5f64,
        );
        let f = |x: i32| x as f64 / 4.0;
        show(
            c"fffffffffffiiiiiiii".as_ptr(),
            f(1),
            f(2),
            f(3),
            f(4),
            f(5),
            f(6),
            f(7),
            f(8),
            f(9),
            f(10),
            f(11),
            1,
            2,
            3,
            4,
            5,
            6,
            7,
            8,
        );
        println!(
            "{}",
            format_with(
                64,
                c"%d %s %.2f %c %ld".as_ptr(),
                5,
                c"text".as_ptr(),
                2.75f64,
                'x' as i32,
                i64::MIN
            )
        );
        println!(
            "{}",
            format_with(8, c"%s".as_ptr(), c"longer than that".as_ptr())
        );
        let (a, b, e) = (
            Mixed { a: 1.5, b: 2 },
            Large { a: [1, 2, 3, 4, 5] },
            Mixed { a: -3.0, b: 4 },
        );
        println!(
            "{:?}",
            structs(
                a, b, 0.5, 200, e, 10u64, 20u64, 30u64, 40u64, 50u64, 9.25f64
            )
        );
        println!("{:?}", many(1, 2, 3, 4, 5, 6, 7, a, 0.125f64, 99u32));
        println!("{:?}", twice(3, 1, 1.0f64, 2, 2.0f64, 3, 3.0f64));
        println!("{} {}", outer(), outer(1, 2.0f64));
        println!("{}", Counter(1).add(2, 10, 3, 20, 4).add(1, 0, 5).0);
        println!(
            "{:?} {:?}",
            made::<String>(3, c"made"),
            made::<u32>(4, c"").1
        );
        // By a pointer, and by C.
        let by: unsafe extern "C" fn(u32, ...) -> i64 = sum;
        println!("{}", std::hint::black_box(by)(2, 40i64, 2i64));
        println!(
            "{}",
            (sum as unsafe extern "C" fn(u32, ...) -> i64)(1, 5i64)
        );
        println!(
            "{}",
            (<u32 as Make>::make as unsafe extern "C" fn(...) -> u32)(6u32)
        );
        let mut text = [0u8; 32];
        snprintf(
            text.as_mut_ptr().cast(),
            32,
            c"%g-%s-%d".as_ptr(),
            1.25f64,
            c"s".as_ptr(),
            3,
        );
        println!("{:?}", CStr::from_bytes_until_nul(&text).unwrap());
    }
}
