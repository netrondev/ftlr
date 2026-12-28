//! Inclusive ranges of all kinds, and counters that are multiplied.
use std::hint::black_box as b;
fn mix(h: &mut u64, x: u64) {
    *h = (h.rotate_left(7) ^ x).wrapping_mul(0x9e37_79b9_7f4a_7c15);
}
macro_rules! ends { ($($t:ty)*) => { $({
    let (lo, hi) = (<$t>::MIN, <$t>::MAX);
    for (x, y) in [(lo, lo), (lo, lo + 1), (hi - 3, hi), (hi, hi), (hi, hi - 1), (hi - 5, hi - 1), (5, 4), (5, 5), (3, 20), (hi, lo), (1, 0)] {
        let (x, y) = (b(x), b(y)); let mut h = 1u64; let mut n = 0u32;
        for i in x..=y { mix(&mut h, i as u64); n += 1; }
        for i in x..=y { if i as u64 % 3 == 1 { continue; } mix(&mut h, i as u64); if n > 7 && i as u64 % 5 == 2 { break; } }
        for i in (x..=y).rev() { mix(&mut h, i as u64); }
        let mut r = x..=y; r.next(); mix(&mut h, r.is_empty() as u64); while let Some(i) = r.next() { mix(&mut h, i as u64 ^ 9); if i as u64 % 7 == 6 { break; } } mix(&mut h, r.is_empty() as u64); mix(&mut h, r.count() as u64);
        let mut last = None; for i in x..=y { last = Some(i); } mix(&mut h, last.map_or(77, |x| x as u64));
        for i in x..=hi { mix(&mut h, i as u64); n += 1; if n > 40 { break; } }
        for i in x..=(hi - 1) { mix(&mut h, i as u64); n += 1; if n > 60 { break; } }
        println!("{} {x} {y} {n} {h:016x} {}", stringify!($t), (x..=y).fold(0u64, |a, i| a.wrapping_mul(3) ^ i as u64));
    }
})* } }
#[inline(never)]
fn tri(c: &mut [[f64; 50]; 50], a: &[[f64; 60]; 50], alpha: f64) {
    for i in 0..50 {
        for k in 0..60 {
            for j in 0..=i {
                c[i][j] += alpha * a[i][k] * a[j][k];
            }
        }
    }
}
#[inline(never)]
fn column(a: &[[u32; 37]; 41], k: usize) -> u32 {
    let mut s = 0u32;
    for i in 0..41 {
        s = s.wrapping_mul(5) ^ a[i][k];
    }
    s
}
#[inline(never)]
fn far(n: usize, step: usize) -> usize {
    let mut s = 0usize;
    let mut i = 3;
    while i < n {
        s = s.wrapping_add(i.wrapping_mul(1000003)) ^ i.wrapping_mul(77);
        i += 4;
        if s & 0xff == 0x31 {
            i += step;
        }
    }
    s
}
#[inline(never)]
fn cols(a: &mut [f64; 1200], w: usize) {
    let p = a.as_mut_ptr();
    unsafe {
        for j in 0..w {
            for i in 1..30 {
                *p.add(i * 40 + j) += *p.add((i - 1) * 40 + j) * 0.5 + *p.add(j);
            }
        }
    }
}
fn main() {
    ends!(u8 i8 u16 i16 u32 i32 u64 i64 usize isize);
    for x in ['a'..='e', '\u{d7fd}'..='\u{e002}', '\u{10fffe}'..=char::MAX] {
        println!("{:?}", b(x).map(|c| c as u32).collect::<Vec<_>>());
    }
    let mut c = [[0.5; 50]; 50];
    let mut a = [[0.0; 60]; 50];
    let mut k = 0.0;
    for r in &mut a {
        for x in r {
            k += 0.37;
            *x = k;
        }
    }
    tri(b(&mut c), b(&a), b(2.0));
    println!("{c:?}");
    let mut t = [[0u32; 37]; 41];
    let mut k = 1u32;
    for r in &mut t {
        for x in r {
            k = k.wrapping_mul(69069).wrapping_add(1);
            *x = k;
        }
    }
    for k in 0..37 {
        println!("{}", column(b(&t), k));
    }
    for n in [0, 3, 4, 7, 8, 100, 5000] {
        println!("{} {}", far(b(n), 0), far(b(n), 3));
    }
    let mut m = [0.0; 1200];
    for i in 0..1200 {
        m[i] = i as f64 * 0.25;
    }
    cols(b(&mut m), b(40));
    println!("{m:?}");
}
