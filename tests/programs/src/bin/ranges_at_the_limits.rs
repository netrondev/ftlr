//! Loops over ranges that start or end at the limits of their types.
use std::hint::black_box as bb;
#[inline(never)]
fn d32(x: i32) -> [i32; 8] {
    [
        x / 2,
        x % 2,
        x / 4,
        x % 4,
        x / 1024,
        x % 1024,
        x / (1 << 30),
        x % (1 << 30),
    ]
}
#[inline(never)]
fn d64(x: i64) -> [i64; 6] {
    [x / 2, x % 2, x / 8, x % 8, x / (1 << 30), x % (1 << 30)]
}
#[inline(never)]
fn dsize(l: isize, r: isize) -> isize {
    l + (r - l) / 2
}
#[inline(never)]
fn d8(x: i8, y: i16) -> [i32; 4] {
    [
        (x / 2) as i32,
        (x % 4) as i32,
        (y / 16) as i32,
        (y % 16) as i32,
    ]
}
// The place that is summed into is also read under another index.
#[inline(never)]
fn alias_read(a: &mut [f64], j: usize, n: usize) {
    for k in 0..n {
        a[j] += a[k] * 0.5;
    }
}
#[inline(never)]
fn alias_int(a: &mut [i32], j: usize, n: usize) -> i32 {
    let mut s = 0;
    for k in 0..n {
        a[j] = a[j].max(a[k]) + 1;
        s ^= a[k];
    }
    s
}
#[inline(never)]
unsafe fn two(p: *mut i32, q: *mut i32, n: usize) {
    unsafe {
        for k in 0..n {
            *p += *q.add(k);
            *q.add(k) ^= 1;
        }
    }
}
#[inline(never)]
unsafe fn other_type(p: *mut u64, n: usize) -> u64 {
    let mut s = 0u64;
    unsafe {
        for k in 0..n {
            *p = (*p).wrapping_mul(31).wrapping_add(k as u64);
            s = s.wrapping_add((*(p as *const f64)).to_bits() ^ *(p as *const u32) as u64);
        }
    }
    s
}
#[inline(never)]
unsafe fn part(p: *mut u32, n: usize) -> u32 {
    let mut s = 0u32;
    unsafe {
        for k in 0..n {
            *p = (*p).wrapping_mul(7).wrapping_add(k as u32);
            s = s.wrapping_add(*(p as *const u8).add(k % 4) as u32);
        }
    }
    s
}
#[inline(never)]
fn early(a: &mut [i32], j: usize, stop: i32) -> usize {
    let mut k = 0;
    while k < a.len() {
        a[j] += a[k];
        if a[j] > stop {
            return k;
        }
        k += 1;
    }
    k
}
#[inline(never)]
fn conditional(a: &mut [i32], j: usize) {
    for k in 0..a.len() {
        if a[k] % 2 != 0 {
            a[j] += k as i32;
        }
    }
}
#[inline(never)]
fn panics(a: &mut Vec<i32>, j: usize, n: usize) {
    for k in 0..n {
        a[j] += a[k];
    }
}
#[inline(never)]
fn nested(a: &mut [i64], n: usize) {
    for i in 0..n {
        for j in 0..n {
            for k in 1..n {
                a[i * n + j] =
                    a[i * n + j].wrapping_add(a[(i ^ 1) * n + k].wrapping_mul(a[(k - 1) * n + j]));
            }
        }
    }
}
#[inline(never)]
fn arms(a: &mut [i32], i: usize, j: usize, c: bool) -> i32 {
    a[i] = 5;
    let x = a[j];
    if c {
        a[j] = 9;
        a[i] + x
    } else {
        let y = a[i];
        a[i] = y + 1;
        a[i] + a[j] + x
    }
}
#[inline(never)]
fn min3(p: &mut [i32], q: &[i32], r: i32) {
    for k in 0..p.len() {
        p[k] = if p[k] < q[k] + r { p[k] } else { q[k] + r };
    }
}
#[inline(never)]
fn scaled(a: &mut [u16], b: &[u64], i: usize) -> u64 {
    let x = a[i] as u64;
    if x > 3 {
        a[i] = b[i] as u16;
        b[i + 1] + a[i] as u64
    } else {
        a[i] += 1;
        b[i] ^ a[i + 1] as u64
    }
}
fn main() {
    for x in [
        0,
        1,
        -1,
        2,
        -2,
        3,
        -3,
        7,
        -7,
        1023,
        -1023,
        -1024,
        -1025,
        i32::MAX,
        i32::MIN,
        i32::MIN + 1,
        1 << 30,
        -(1 << 30),
    ] {
        println!("{:?} {:?}", d32(bb(x)), d64(bb(x as i64 * 77)));
    }
    for x in [i64::MIN, i64::MIN + 1, i64::MAX, -1 << 33] {
        println!("{:?}", d64(bb(x)));
    }
    println!(
        "{} {} {}",
        dsize(bb(-7), bb(2)),
        dsize(bb(3), bb(-8)),
        dsize(bb(isize::MIN / 2), bb(-1))
    );
    for x in [-128i8, -127, -5, -1, 0, 5, 127] {
        println!("{:?}", d8(bb(x), bb(x as i16 * 250)));
    }
    for j in 0..6 {
        let mut a = [1.0, 2.5, -3.0, 4.0, 0.125, 9.0];
        alias_read(&mut a, bb(j), bb(6));
        println!("{a:?}");
    }
    for j in 0..5 {
        let mut a = [3, 9, -1, 12, 4];
        let s = alias_int(&mut a, bb(j), bb(5));
        println!("{a:?} {s}");
    }
    for o in 0..4 {
        let mut a = [5, 6, 7, 8, 9, 10];
        let p = a.as_mut_ptr();
        unsafe { two(p.add(bb(o)), p.add(bb(1)), bb(5)) }
        println!("{a:?}");
    }
    let mut v = 12345u64;
    println!("{} {v}", unsafe { other_type(&mut v, bb(9)) });
    println!("{v}");
    let mut w = 999u32;
    println!("{}", unsafe { part(&mut w, bb(11)) });
    println!("{w}");
    for s in [0, 10, 1000] {
        let mut a = [1, 2, 3, 4, 5];
        println!("{} {a:?}", early(&mut a, bb(2), bb(s)));
        println!("{a:?}");
    }
    for j in 0..4 {
        let mut a = [1, 2, 3, 5];
        conditional(&mut a, bb(j));
        println!("{a:?}");
    }
    let mut a = vec![1, 2, 3, 4];
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        panics(&mut a, bb(1), bb(6))
    }));
    println!("{} {a:?}", r.is_err());
    let mut m: Vec<i64> = (0..64).map(|x| x * x - 7 * x).collect();
    nested(&mut m, bb(8));
    println!("{m:?}");
    for (i, j) in [(0, 0), (0, 1), (2, 1)] {
        for c in [true, false] {
            let mut a = [1, 2, 3];
            println!("{} {a:?}", arms(&mut a, bb(i), bb(j), bb(c)));
            println!("{a:?}");
        }
    }
    let mut p = [5, 1, 9, -4, 100, 6, 7];
    min3(&mut p, &[1, 2, 3, 4, 5, 6, 7], bb(2));
    println!("{p:?}");
    let mut a = [1u16, 7, 3, 65535];
    let b = [10u64, 70000, 30, 40, 50];
    for i in 0..3 {
        println!("{} {a:?}", scaled(&mut a, &b, bb(i)));
    }
    println!("{a:?}");
}
