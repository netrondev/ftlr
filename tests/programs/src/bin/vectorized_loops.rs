//! Loops that the vectorizer takes, with every length, offset and overlap.

use std::fmt::Debug;
fn h<T: Debug>(x: &T) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in format!("{x:?}").bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3)
    }
    h
}
macro_rules! ints {
    ($m:ident $t:ident) => {
        mod $m {
            #[inline(never)]
            pub fn sum(a: &[$t]) -> $t {
                let mut s: $t = 3;
                for &x in a {
                    s = s.wrapping_add(x)
                }
                s
            }
            #[inline(never)]
            pub fn xor(a: &[$t]) -> $t {
                a.iter().fold(0, |s, x| s ^ x)
            }
            #[inline(never)]
            pub fn and(a: &[$t]) -> $t {
                a.iter().fold(!0, |s, x| s & x)
            }
            #[inline(never)]
            pub fn or(a: &[$t]) -> $t {
                a.iter().fold(0, |s, x| s | (x >> 1))
            }
            #[inline(never)]
            pub fn mix(a: &mut [$t], b: &[$t], k: $t) {
                for (x, y) in a.iter_mut().zip(b) {
                    *x = x.wrapping_mul(*y).wrapping_sub(k) ^ (y << 3)
                }
            }
            #[inline(never)]
            pub fn pick(a: &mut [$t], b: &[$t], k: $t) {
                for (x, y) in a.iter_mut().zip(b) {
                    *x = if *y < k { x.wrapping_add(1) } else { *y }
                }
            }
            #[inline(never)]
            pub fn range(a: &mut [$t]) {
                for x in a {
                    if *x >= 20 && *x <= 90 {
                        *x ^= 32
                    }
                }
            }
            #[inline(never)]
            pub fn cmps(a: &[$t], b: &[$t], o: &mut [$t]) {
                let n = a.len();
                for i in 0..n {
                    o[i] = (a[i] <= b[i]) as $t + (a[i] > b[i]) as $t * 2
                }
            }
            #[inline(never)]
            pub unsafe fn raw(p: *mut $t, q: *const $t, n: usize) {
                unsafe {
                    for i in 0..n {
                        *p.add(i) = (*q.add(i)).wrapping_add(5)
                    }
                }
            }
            #[inline(never)]
            pub fn both(a: &[$t], b: &[$t], o: &mut [$t], z: bool) {
                let n = a.len();
                for i in 0..n {
                    o[i] = ((a[i] < b[i] && a[i] > 9) as $t) << 2 | (a[i] == b[i] || z) as $t
                }
            }
            #[inline(never)]
            pub fn bools(a: &[$t], o: &mut [bool], z: bool) {
                for (x, o) in a.iter().zip(o) {
                    *o = (*x > 40) & z
                }
            }
            #[inline(never)]
            pub fn count(a: &[$t]) -> $t {
                let mut n: $t = 0;
                for &x in a {
                    n = n.wrapping_add((x > 40) as $t)
                }
                n
            }
            #[inline(never)]
            pub fn fill(a: &mut [$t], k: $t) {
                for x in a {
                    *x = k
                }
            }
            #[inline(never)]
            pub fn last(a: &[$t]) -> ($t, usize) {
                let (mut l, mut n) = (0, 0);
                for &x in a {
                    l = x >> 2;
                    n += 1
                }
                (l, n)
            }
            pub fn run() -> u64 {
                let mut r = 0u64;
                let mut g = |x: u64| r = (r ^ x).wrapping_mul(0x9E3779B97F4A7C15).rotate_left(7);
                for n in 0..70usize {
                    for off in [0, 1, 3] {
                        let v: Vec<$t> = (0..n + off)
                            .map(|i| {
                                (i as u64).wrapping_mul(0x9E3779B97F4A7C15).rotate_left(23) as $t
                            })
                            .collect();
                        let a = &v[off..];
                        let w: Vec<$t> = v.iter().rev().copied().collect();
                        let b = &w[off..];
                        g(super::h(&(sum(a), xor(a), and(a), or(a), last(a))));
                        let mut c = a.to_vec();
                        mix(&mut c, b, 7);
                        g(super::h(&c));
                        pick(&mut c, b, 50);
                        g(super::h(&c));
                        range(&mut c);
                        g(super::h(&c));
                        let mut o = vec![0; n + 2];
                        cmps(a, b, &mut o);
                        g(super::h(&o));
                        both(a, b, &mut o, n % 3 == 0);
                        g(super::h(&o));
                        let mut u = vec![false; n];
                        bools(a, &mut u, n % 4 != 0);
                        g(super::h(&u));
                        g(count(a) as u64);
                        fill(&mut c, 77);
                        g(super::h(&c));
                        for d in 0..20 {
                            let mut z = v.clone();
                            z.resize(n + 45, 1);
                            let p = z.as_mut_ptr();
                            unsafe { raw(p.add(d), p.add(10), n) };
                            g(super::h(&z));
                        }
                    }
                }
                r
            }
        }
    };
}
ints!(m_u8 u8);
ints!(m_i8 i8);
ints!(m_u16 u16);
ints!(m_i16 i16);
ints!(m_u32 u32);
ints!(m_i32 i32);
ints!(m_u64 u64);
ints!(m_i64 i64);
ints!(m_us usize);
#[inline(never)]
fn axpy(y: &mut [f64], x: &[f64], a: f64) {
    for (y, x) in y.iter_mut().zip(x) {
        *y += a * x
    }
}
#[inline(never)]
fn fl(y: &mut [f32], x: &[f32]) {
    for i in 0..y.len().min(x.len()) {
        y[i] = (y[i] - x[i]) / 3.0
    }
}
#[inline(never)]
fn fsum(x: &[f64]) -> f64 {
    let mut s = 0.0;
    for v in x {
        s += v
    }
    s
}
#[inline(never)]
fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}
#[inline(never)]
fn joined(a: i32, b: i32, c: u8) -> u32 {
    let mut r = 0;
    if a > 3 && b > 4 {
        r += 1
    }
    if a > 3 || b > 4 {
        r += 2
    }
    if !(a > 3) && b > 4 {
        r += 4
    }
    if a > 3 || !(b > 4) {
        r += 8
    }
    if c >= b'a' && c <= b'z' {
        r += 16
    }
    if c < 10 || c > 250 {
        r += 32
    }
    if c > 200 && c < 100 {
        r += 64
    }
    if (1..=255).contains(&c) {
        r += 128
    }
    r
}
fn main() {
    println!(
        "{:x} {:x} {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
        m_u8::run(),
        m_i8::run(),
        m_u16::run(),
        m_i16::run(),
        m_u32::run(),
        m_i32::run(),
        m_u64::run(),
        m_i64::run(),
        m_us::run()
    );
    for n in [0, 1, 2, 5, 8, 9, 31, 64, 65, 67] {
        let x: Vec<f64> = (0..n).map(|i| i as f64 * 1.37 - 5.0).collect();
        let mut y = x.clone();
        y.reverse();
        axpy(&mut y, &x, 0.3);
        let mut f: Vec<f32> = x.iter().map(|&x| x as f32).collect();
        let g = f.clone();
        fl(&mut f, &g[n / 2..]);
        println!("{} {:x} {:x}", fsum(&y), h(&y), h(&f));
    }
    println!(
        "{}",
        lower("Hello WORLD [\\]^_` @AZ az{ ÄÖ The quick BROWN fox JUMPS over")
    );
    let mut t = 0u64;
    for a in 0..8 {
        for b in 0..8 {
            for c in 0..=255 {
                t = t.wrapping_mul(31).wrapping_add(joined(a, b, c) as u64)
            }
        }
    }
    println!("{t:x}");
}
