//! Large values that move from place to place, with changes, calls, panics and drops in between.
use std::hint::black_box as b;
#[derive(Clone, Copy, Debug, PartialEq)]
struct Big {
    a: [u64; 6],
    k: u32,
    f: f64,
    z: [u8; 13],
}
#[derive(Debug)]
struct Own {
    n: [u32; 9],
    s: String,
    v: Vec<Big>,
}
impl Drop for Own {
    fn drop(&mut self) {
        println!("drop {} {:?} {}", self.s, &self.n[..3], self.v.len());
    }
}
fn big(x: u64) -> Big {
    Big {
        a: [x, x + 1, x * 2, x ^ 5, 9, x << 3],
        k: x as u32,
        f: x as f64 / 4.0,
        z: [x as u8; 13],
    }
}
#[inline(never)]
fn see(x: &Big) -> u64 {
    x.a.iter().sum::<u64>() + x.k as u64 + x.z[12] as u64
}
#[inline(never)]
fn change(x: &mut Big) {
    x.a[2] += 100;
    x.k ^= 7;
}
#[inline(never)]
fn take(x: Big) -> Big {
    let mut y = x;
    y.a[0] += 1;
    y
}
#[inline(never)]
fn moves(x: Big) -> (Big, Big, Big, u64) {
    let mut p = x;
    let q = p;
    p.a[1] = 77;
    let r = p;
    p.f = 1.5;
    let s = [p, q, r];
    let t = s;
    (t[0], t[1], t[2], q.a[1] + r.a[1] + s[2].a[5])
}
#[inline(never)]
fn through(p: &mut Big, q: &mut Big) -> Big {
    let t = *p;
    *p = *q;
    *q = t;
    let u = *p;
    p.k += 1;
    let w = u;
    q.a = w.a;
    change(p);
    let z = *q;
    *q = *p;
    z
}
#[inline(never)]
fn swap(v: &mut [Big], i: usize, j: usize) {
    let t = v[i];
    v[i] = v[j];
    v[j] = t;
}
#[inline(never)]
fn own(x: u64, fails: bool) -> Own {
    let mut o = Own {
        n: [x as u32; 9],
        s: format!("o{x}"),
        v: vec![big(x)],
    };
    let mut p = std::mem::replace(&mut o.n, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
    p[0] += 1;
    let q = p;
    o.v.push(big(q[0] as u64));
    if fails {
        let m = o;
        let l = Own {
            n: q,
            s: "inner".into(),
            v: vec![],
        };
        if b(true) {
            panic!("fails {}", l.n[0] + m.n[0]);
        }
        return m;
    }
    o.n = q;
    let m = o;
    let k = m;
    k
}
#[inline(never)]
fn parts(x: &[u8; 64]) -> [u8; 64] {
    let a = *x;
    let mut b2 = [0u8; 64];
    b2[..32].copy_from_slice(&a[32..]);
    b2[32..].copy_from_slice(&a[..32]);
    let c = b2;
    let mut d = [0u8; 64];
    d[8..40].copy_from_slice(&c[20..52]);
    d[0] = c[63];
    d
}
#[inline(never)]
fn over(v: &mut [u32; 40]) {
    let t = *v;
    v.copy_within(3..23, 8);
    let u = *v;
    for i in 0..40 {
        v[i] = v[i].wrapping_mul(3) ^ t[(i + 1) % 40] ^ u[39 - i];
    }
}
#[inline(never)]
fn round(n: usize) -> u64 {
    let mut s = big(3);
    let mut h = 0u64;
    for i in 0..n {
        let t = s;
        s = big(i as u64);
        s.a[i % 6] ^= t.a[(i + 1) % 6];
        let u = t;
        h = h.wrapping_mul(31) ^ see(&u) ^ see(&s);
        if i % 3 == 0 {
            s = u;
        }
    }
    h
}
#[inline(never)]
fn option(x: Option<Big>, y: Big) -> Big {
    let z = match x {
        Some(mut v) => {
            v.k = 5;
            v
        }
        None => y,
    };
    let r: Result<Big, [u64; 9]> = if z.k == 5 { Ok(z) } else { Err([z.a[0]; 9]) };
    match r {
        Ok(v) => v,
        Err(e) => big(e[8]),
    }
}
fn main() {
    let mut x = b(big(10));
    let mut y = big(b(20));
    println!("{:?}", moves(x));
    println!("{:?} {x:?} {y:?}", through(&mut x, &mut y));
    println!("{:?} {}", take(take(x)), see(&x));
    let mut v: Vec<Big> = (0..5).map(big).collect();
    swap(&mut v, 1, 3);
    swap(&mut v, 2, 2);
    println!("{v:?}");
    {
        let o = own(4, false);
        println!("{:?}", o.n);
        let p = Box::new(o);
        let q = *p;
        println!("{} {:?}", q.s, q.v);
    }
    println!("{}", std::panic::catch_unwind(|| own(6, true)).is_err());
    let mut a = [0u8; 64];
    for i in 0..64 {
        a[i] = (i * 7) as u8;
    }
    println!("{:?}", parts(&a));
    let mut w = [0u32; 40];
    for i in 0..40 {
        w[i] = (i * i + 3) as u32;
    }
    over(&mut w);
    println!("{w:?}");
    println!("{}", round(b(50)));
    println!(
        "{:?} {:?} {:?}",
        option(Some(x), y),
        option(None, y),
        option(None, option(Some(y), x))
    );
    let t = [[1.5f64; 12]; 3];
    let mut u = t;
    u[1][4] = 2.0;
    let z = u;
    u[1] = t[2];
    println!("{z:?} {u:?}");
}
