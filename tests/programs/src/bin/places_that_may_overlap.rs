//! Loops with a place that stays the same while others move, at every distance, also overlapping.
use std::hint::black_box as b;
const N: usize = 48;
fn mix(h: &mut u64, x: u64) {
    *h = (h.rotate_left(7) ^ x).wrapping_mul(0x9e37_79b9_7f4a_7c15);
}
fn show(name: &str, h: u64) {
    println!("{name} {h:016x}");
}
#[inline(never)]
unsafe fn sum(q: *mut f64, a: *const f64, n: usize) {
    unsafe {
        for i in 0..n {
            *q += *a.add(i) * 1.5;
        }
    }
}
#[inline(never)]
unsafe fn two(q: *mut i32, a: *const i32, s: *mut i32, r: *const i32, n: usize) {
    unsafe {
        for i in 0..n {
            *s.add(i) = (*s.add(i)).wrapping_add((*r).wrapping_mul(*a.add(i)));
            *q = (*q).wrapping_add(*a.add(i) ^ i as i32);
        }
    }
}
#[inline(never)]
unsafe fn scale(c: *mut f64, k: *const f64, d: *const f64, n: usize) {
    unsafe {
        for i in 0..n {
            *c.add(i) += 0.25 * *k * *d.add(i);
        }
    }
}
#[inline(never)]
unsafe fn down(q: *mut u64, a: *mut u64, n: usize) {
    unsafe {
        let mut i = 0;
        let mut p = a.add(n);
        while i != n {
            p = p.sub(1);
            *p = (*p).wrapping_add(*q);
            *q = (*q).rotate_left(3) ^ *p;
            i += 1;
        }
    }
}
#[inline(never)]
unsafe fn column(q: *mut f32, a: *const f32, w: usize, n: usize) {
    unsafe {
        for i in 0..n {
            *q += *a.add(i * w) * 0.5;
        }
    }
}
#[inline(never)]
unsafe fn even(q: *mut u32, a: *mut u32, n: usize) {
    unsafe {
        let mut i = 0;
        while i != n {
            *q = (*q).wrapping_mul(31).wrapping_add(*a.add(i));
            *a.add(i + 1) = i as u32 ^ *q;
            i += 2;
        }
    }
}
#[inline(never)]
unsafe fn last(q: *mut u16, a: *const u16, n: usize) -> (usize, u16) {
    unsafe {
        let (mut i, mut m) = (0, 0);
        let mut seen = 0;
        while i < n {
            m = (*a.add(i)).max(*q);
            *q = m ^ 1;
            seen += m as usize;
            i += 1;
        }
        (seen + i, m)
    }
}
#[inline(never)]
unsafe fn both(p: *mut u32, q: *mut u32, a: *const u32, n: usize) {
    unsafe {
        for i in 0..n {
            *p = (*p).wrapping_add(*a.add(i));
            *q = (*q).wrapping_mul(3) ^ *p;
        }
    }
}
#[inline(never)]
unsafe fn before(q: *mut u32, a: *mut u32, n: usize) {
    unsafe {
        for i in 0..n {
            *q = *a.add(i) + 1;
            *a.add(i) = *q * 2;
        }
    }
}
#[inline(never)]
unsafe fn sizes(q: *mut u8, a: *mut u64, n: usize) {
    unsafe {
        for i in 0..n {
            *a.add(i) = (*a.add(i)).wrapping_mul(3) + *q as u64;
            *q = (*q).wrapping_add(i as u8);
        }
    }
}
fn bicg(a: &[[f64; 40]; 30], s: &mut [f64; 40], q: &mut [f64; 30], p: &[f64; 40], r: &[f64; 30]) {
    for i in 0..30 {
        q[i] = 0.0;
        for j in 0..40 {
            s[j] += r[i] * a[i][j];
            q[i] += a[i][j] * p[j];
        }
    }
}
fn gemm(c: &mut [[f64; 40]; 30], a: &[[f64; 20]; 30], d: &[[f64; 40]; 20]) {
    for i in 0..30 {
        for k in 0..20 {
            for j in 0..40 {
                c[i][j] += 1.5 * a[i][k] * d[k][j];
            }
        }
    }
}
fn main() {
    unsafe {
        for n in [0usize, 1, 2, 3, 4, 5, 6, 9, 17, 32] {
            let (mut h, mut g) = ([1u64; 10], 0u64);
            for at in 0..N {
                let f: Vec<f64> = (0..N * 2).map(|i| i as f64 * 0.75 - 9.0).collect();
                let u: Vec<u32> = (0..N * 2).map(|i| (i * i) as u32 ^ 0x55).collect();
                let hf = |h: &mut u64, v: &[f64]| v.iter().for_each(|x| mix(h, x.to_bits()));
                let hu = |h: &mut u64, v: &[u32]| v.iter().for_each(|x| mix(h, *x as u64));
                let mut v = f.clone();
                let p = v.as_mut_ptr();
                sum(p.add(at), p.add(8), b(n));
                hf(&mut h[0], &v);
                let mut v = u.clone();
                let p = v.as_mut_ptr() as *mut i32;
                two(p.add(at), p.add(8), p.add(30), p.add(N - at), b(n));
                hu(&mut h[1], &v);
                let mut v = u.clone();
                let p = v.as_mut_ptr() as *mut i32;
                two(p.add(at), p.add(8), p.add(10), p.add(at), b(n));
                hu(&mut h[1], &v);
                let mut v = f.clone();
                let p = v.as_mut_ptr();
                scale(p.add(8), p.add(at), p.add(50), b(n));
                hf(&mut h[2], &v);
                let mut v = f.clone();
                let p = v.as_mut_ptr();
                scale(p.add(8), p.add(at), p.add(9), b(n));
                hf(&mut h[2], &v);
                let mut v: Vec<u64> = u.iter().map(|x| *x as u64 * 77).collect();
                let p = v.as_mut_ptr();
                down(p.add(at), p.add(8), b(n));
                v.iter().for_each(|x| mix(&mut h[3], *x));
                let mut v: Vec<f32> = f.iter().map(|x| *x as f32).collect();
                let p = v.as_mut_ptr();
                column(p.add(at), p.add(2), 2, b(n));
                v.iter().for_each(|x| mix(&mut h[4], x.to_bits() as u64));
                let mut v = u.clone();
                let p = v.as_mut_ptr();
                even(p.add(at), p.add(8), b(n) & !1);
                hu(&mut h[5], &v);
                let mut v: Vec<u16> = u.iter().map(|x| *x as u16).collect();
                let p = v.as_mut_ptr();
                let r = last(p.add(at), p.add(8), b(n));
                mix(&mut g, r.0 as u64 ^ (r.1 as u64) << 40);
                v.iter().for_each(|x| mix(&mut g, *x as u64));
                let mut v = u.clone();
                let p = v.as_mut_ptr();
                both(p.add(at), p.add(N - at), p.add(8), b(n));
                hu(&mut h[6], &v);
                let mut v: Vec<u32> = u.iter().map(|x| x & 0xff).collect();
                let p = v.as_mut_ptr();
                if at < 8 || at >= 8 + n {
                    before(p.add(at), p.add(8), b(n));
                }
                hu(&mut h[7], &v);
                let mut v: Vec<u64> = u.iter().map(|x| *x as u64).collect();
                let p = v.as_mut_ptr();
                sizes((p as *mut u8).add(at * 7 + 3), p.add(8), b(n));
                v.iter().for_each(|x| mix(&mut h[8], *x));
                let mut v: Vec<u8> = u.iter().map(|x| *x as u8).collect();
                let p = v.as_mut_ptr();
                let q = p.add(at) as *mut u32;
                for i in 0..b(n) {
                    let x = q.read_unaligned();
                    *p.add(8 + i) ^= x as u8;
                    q.write_unaligned(x.wrapping_add(i as u32 * 0x01010101));
                }
                v.iter().for_each(|x| mix(&mut h[9], *x as u64));
            }
            h.iter()
                .enumerate()
                .for_each(|(k, x)| show(&format!("{n} {k}"), *x));
            show(&format!("{n} last"), g);
        }
    }
    let mut a = [[0.0; 40]; 30];
    let mut k = 0.0;
    for r in &mut a {
        for x in r {
            k += 1.25;
            *x = k;
        }
    }
    let (mut s, mut q, mut p, mut r) = ([0.0; 40], [0.0; 30], [0.0; 40], [0.0; 30]);
    for i in 0..40 {
        p[i] = i as f64 / 7.0;
    }
    for i in 0..30 {
        r[i] = i as f64 / 3.0;
    }
    bicg(b(&a), b(&mut s), b(&mut q), b(&p), b(&r));
    println!("{s:?} {q:?}");
    let (mut c, mut e, mut d) = ([[1.0; 40]; 30], [[0.0; 20]; 30], [[0.0; 40]; 20]);
    for i in 0..20 {
        for j in 0..30 {
            e[j][i] = (i * j) as f64 / 11.0;
        }
        for j in 0..40 {
            d[i][j] = (i + j) as f64 / 13.0;
        }
    }
    gemm(b(&mut c), b(&e), b(&d));
    println!("{:?}", c);
}
