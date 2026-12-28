//! Every cast between floats and integers, at the limits, next to them and far away.
use std::hint::black_box as b;
macro_rules! ints { ($f:ty, $x:expr; $($t:ty)*) => {{ let x: $f = b($x); $(print!(" {}", x as $t);)* println!(); }} }
macro_rules! floats { ($($t:ty: $($v:expr),*;)*) => { $( $({ let x: $t = b($v); println!("{} {x} {:?} {:?} {:x} {:x}", stringify!($t), x as f64, x as f32, (x as f64).to_bits(), (x as f32).to_bits()); })* )* } }
#[inline(never)]
fn image(v: &[f32], out: &mut [u8]) {
    for (o, x) in out.iter_mut().zip(v) {
        *o = (x * 255.0 + 0.5) as u8;
    }
}
#[inline(never)]
fn small(v: &[f64], out: &mut [i32]) {
    for (o, x) in out.iter_mut().zip(v) {
        *o = (x * 3.0) as i32;
    }
}
#[inline(never)]
fn mixed(v: &[f64]) -> (i64, u64, u32, i16, i8, u16) {
    let mut s = (0i64, 0u64, 0u32, 0i16, 0i8, 0u16);
    for &x in v {
        s.0 ^= x as i64;
        s.1 = s.1.rotate_left(3) ^ x as u64;
        s.2 = s.2.rotate_left(3) ^ x as u32;
        s.3 ^= x as i16;
        s.4 ^= x as i8;
        s.5 = s.5.rotate_left(1) ^ x as u16;
    }
    s
}
#[inline(never)]
fn many(v: &[f64; 12]) -> [u64; 12] {
    let mut r = [0; 12];
    for i in 0..12 {
        r[i] = v[i] as u64 + (v[(i + 5) % 12] as i64 as u64 >> 1);
    }
    r
}
const K: (i32, u8, i64, u64, u32, i8) = (
    1e10 as i32,
    -3.0 as u8,
    f64::NAN as i64,
    1e30 as u64,
    4294967295.5 as u32,
    -128.9 as i8,
);
fn main() {
    let mut all = vec![
        0.0f64,
        -0.0,
        0.5,
        -0.5,
        0.999999,
        -0.999999,
        1.0,
        -1.0,
        1.5,
        f64::NAN,
        -f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        1e300,
        -1e300,
    ];
    for bits in [7, 8, 15, 16, 31, 32, 53, 63, 64, 127, 128] {
        let p = 2f64.powi(bits);
        for x in [
            p,
            p - 1.0,
            p + 1.0,
            p - 0.5,
            p + 0.5,
            f64::from_bits(p.to_bits() - 1),
            f64::from_bits(p.to_bits() + 1),
        ] {
            all.push(x);
            all.push(-x);
        }
    }
    for &x in &all {
        ints!(f64, x; i8 u8 i16 u16 i32 u32 i64 u64 isize usize i128 u128);
        ints!(f32, x as f32; i8 u8 i16 u16 i32 u32 i64 u64 isize usize i128 u128);
    }
    floats! { i8: -128, -1, 0, 127; u8: 0, 200, 255; i16: -32768, 32767, -5; u16: 0, 65535; i32: i32::MIN, i32::MAX, -7, 16777217; u32: 0, u32::MAX, 1 << 31, 16777219;
    i64: i64::MIN, i64::MAX, -1, 9007199254740993, -9007199254740993; u64: 0, 5, u64::MAX, 1 << 63, (1 << 63) + 1, (1 << 63) + 1025, (1 << 63) + 1024, u64::MAX - 1024, 9007199254740993; usize: 12, usize::MAX; }
    let f: Vec<f32> = (0..40)
        .map(|i| i as f32 / 31.0 - 0.1)
        .chain([f32::NAN, f32::INFINITY, -9e9])
        .collect();
    let mut o = vec![0u8; f.len()];
    image(&f, &mut o);
    println!("{o:?}");
    let mut o = vec![0i32; all.len()];
    small(&all, &mut o);
    println!("{o:?}");
    println!("{:?} {K:?}", mixed(&all));
    let mut a = [0.0; 12];
    for (k, x) in a.iter_mut().enumerate() {
        *x = all[k * 7 + 9];
    }
    println!("{:?}", many(&a));
    println!(
        "{} {}",
        'z' as u32 as f32,
        (b(3.99f32) as u8 as char) as u32
    );
}
