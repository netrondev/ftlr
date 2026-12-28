//! Constants and loads of floats as operands.
use std::hint::black_box as bb;
macro_rules! tests {
    ($t:ident, $u:ident, $m:ident) => {
        mod $m {
            use super::bb;
            #[inline(never)]
            fn consts(x: $t) -> [$t; 12] {
                [
                    x + 1.5,
                    1.5 + x,
                    x - 2.25,
                    2.25 - x,
                    x * 0.1,
                    0.1 * x,
                    x / 3.0,
                    3.0 / x,
                    x + 0.0,
                    x + -0.0,
                    x * -0.0,
                    0.0 - x,
                ]
            }
            #[inline(never)]
            fn special(x: $t) -> [$t; 8] {
                [
                    x + $t::INFINITY,
                    x - $t::INFINITY,
                    x * $t::NAN,
                    x * $t::MAX,
                    x * $t::MIN_POSITIVE,
                    x / 0.0,
                    0.0 / x,
                    $t::EPSILON - x,
                ]
            }
            #[inline(never)]
            fn compare(x: $t) -> [bool; 12] {
                [
                    x < 1.5,
                    x <= 1.5,
                    x > 1.5,
                    x >= 1.5,
                    x == 1.5,
                    x != 1.5,
                    1.5 < x,
                    1.5 >= x,
                    x == 0.0,
                    x < 0.0,
                    x > -0.0,
                    x != x,
                ]
            }
            #[inline(never)]
            fn loads(a: &[$t], b: &[$t], i: usize) -> [$t; 8] {
                [
                    a[i] + b[i],
                    a[i] - b[i],
                    b[i] - a[i],
                    a[i] * b[i],
                    a[i] / b[i],
                    b[i] / a[i],
                    a[i] + a[i],
                    (a[i] - 1.0) * (b[i] + 7.5),
                ]
            }
            #[inline(never)]
            fn between(a: &mut [$t], i: usize, j: usize, x: $t) -> [$t; 5] {
                let p = a[i];
                a[j] = x;
                let q = x + p;
                let r = a[i];
                a[i] = q;
                let s = q - r;
                let t = a[j];
                a[j] += 1.0;
                [q, s, s / t, a[i], x * a[j]]
            }
            #[inline(never)]
            fn raw(p: *mut $t, q: *mut $t, x: $t) -> $t {
                unsafe {
                    let v = *p;
                    *q = 9.0;
                    let w = v * x;
                    *p = 2.0;
                    w + *q - *p
                }
            }
            #[inline(never)]
            fn stencil(a: &mut [$t], n: usize) {
                for _ in 0..n {
                    for i in 1..a.len() - 1 {
                        a[i] = 0.125 * (a[i - 1] - 2.0 * a[i] + a[i + 1]) + a[i]
                    }
                }
            }
            #[inline(never)]
            fn many(x: $t, y: $t) -> $t {
                let (mut s, mut x) = (0.5, x);
                for k in 0..20 {
                    let (a, b, c, d) = (x * 1.1, x + 2.2, x - 3.3, 4.4 / (x + 5.0));
                    let (e, f, g, h) = (a * y, b / 6.6, c + a, d - b);
                    let (i, j, k2, l) = (e + 1.7, f * 1.8, g - 1.9, h / 2.1);
                    s += a + b * c - d + e * f - g + h * i - j + k2 * l;
                    x = s * 1e-3 + k as $t;
                }
                s
            }
            #[inline(never)]
            fn conv(x: $t) -> (i32, u8, i64, u64, $u) {
                (
                    x as i32,
                    (x * 2.5) as u8,
                    (x + 0.5) as i64,
                    x as u64,
                    (x * 1.25) as $u,
                )
            }
            pub fn run() {
                let h = |v: &[$t]| {
                    v.iter()
                        .map(|x| {
                            if x.is_nan() {
                                "nan".into()
                            } else {
                                format!("{:x}", x.to_bits())
                            }
                        })
                        .collect::<Vec<String>>()
                        .join(" ")
                };
                let v: [$t; 11] = bb([
                    0.0,
                    -0.0,
                    1.5,
                    -1.5,
                    3.7,
                    1e30,
                    -1e-30,
                    $t::NAN,
                    $t::INFINITY,
                    $t::MIN_POSITIVE / 4.0,
                    255.9,
                ]);
                for &x in &v {
                    println!(
                        "{} | {} | {:?} | {:?}",
                        h(&consts(x)),
                        h(&special(x)),
                        compare(x),
                        conv(x)
                    )
                }
                for i in 0..v.len() {
                    let mut w = v;
                    w.reverse();
                    println!("{}", h(&loads(&v, &w, i)));
                    for j in [i, (i + 3) % 11] {
                        let mut a = v;
                        println!("{} {}", h(&between(&mut a, i, j, 2.5)), h(&a));
                        let p = a.as_mut_ptr();
                        println!("{}", h(&[raw(p, unsafe { p.add(j) }, 1.5), raw(p, p, 0.5)]))
                    }
                }
                let mut a: Vec<$t> = (0..50).map(|k| (k * k % 17) as $t).collect();
                stencil(&mut a, bb(30));
                println!(
                    "{} {}",
                    h(&a),
                    h(&[many(1.25, bb(0.75)), many(-3.0, bb(1e3))])
                )
            }
        }
    };
}
tests!(f64, f32, d);
tests!(f32, f64, s);
fn main() {
    d::run();
    s::run()
}
