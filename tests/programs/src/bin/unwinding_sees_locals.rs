//! What a cleanup sees of a local that is written around a panic.

struct D {
    n: u64,
    m: [u64; 2],
}
impl Drop for D {
    #[inline(always)]
    fn drop(&mut self) {
        println!("drop {} {:?}", self.n, self.m);
    }
}
#[inline(never)]
fn may(k: u64) -> u64 {
    if k == 3 {
        panic!("three")
    }
    k * 2
}
#[inline(never)]
fn a(k: u64) -> u64 {
    let mut d = D { n: 1, m: [0, 0] };
    d.n = 5;
    let x = may(k);
    d.n = 6;
    let y = may(k + 1);
    d.n = 7;
    d.m[1] = x + y;
    x + y
}
#[inline(never)]
fn l(v: &[u64]) -> u64 {
    let mut d = D { n: 0, m: [0, 0] };
    for (i, x) in v.iter().enumerate() {
        d.n += x;
        d.m[i & 1] = d.n;
        d.m[0] ^= may(*x);
    }
    d.n
}
#[inline(never)]
fn quiet(v: &[u64], out: &mut u64, stop: u64) -> usize {
    let mut i = 0;
    while i < v.len() {
        if v[i] == stop {
            return i;
        }
        *out += v[i];
        i += 1;
    }
    i + 100
}
#[inline(never)]
fn nest(m: &mut [[u32; 5]; 5], c: &mut u32) {
    for i in 0..5 {
        let mut j = 0;
        while j < 5 {
            if j == i {
                j += 1;
                continue;
            }
            m[i][j] += *c;
            *c += m[j][i] & 3;
            j += 1;
        }
    }
}
#[inline(never)]
fn alias(p: &mut [u32], q: *const u32) -> u32 {
    let mut s = 0;
    for x in p.iter_mut() {
        *x += 1;
        s += unsafe { *q };
    }
    s
}
fn main() {
    for k in 0..5 {
        println!("{:?}", std::panic::catch_unwind(|| a(k)).ok());
    }
    for v in [&[1, 2, 4][..], &[1, 2, 3, 4], &[], &[3]] {
        println!("{:?}", std::panic::catch_unwind(|| l(v)).ok());
    }
    let mut o = 0;
    println!("{} {}", quiet(&[1, 2, 3, 4], &mut o, 3), o);
    println!("{} {}", quiet(&[1, 2, 3, 4], &mut o, 9), o);
    println!("{} {}", quiet(&[], &mut o, 9), o);
    let mut m = [[1; 5]; 5];
    let mut c = 1;
    nest(&mut m, &mut c);
    println!("{m:?} {c}");
    let mut p = [1, 2, 3];
    let q = &raw const p[1];
    println!("{}", alias(&mut p, q));
}
