use std::hint::black_box as bb;
macro_rules! go { ($t:ident) => {{
    let v: Vec<$t> = vec![0.0, -0.0, 1.0, -1.0, 0.5, 2.5, -3.5, 1e10, -1e20, 1e38, 127.5, -128.9, 255.9, 256.0, 9.3e18, 1.9e19, 3.4e37,
        $t::MAX, $t::MIN_POSITIVE, $t::EPSILON, $t::INFINITY, $t::NEG_INFINITY, $t::NAN];
    for &a in &v {
        let a = bb(a);
        println!("{a:?} {a} {:?}", (a as i8, a as u8, a as i16, a as u16, a as i32, a as u32, a as i64, a as u64, a as i128, a as u128, a as f32, a as f64));
        println!("{:?}", (a.floor(), a.ceil(), a.trunc(), a.round(), a.round_ties_even(), a.abs(), a.sqrt(), a.signum(), a.powi(3), a.classify(), a.is_nan()));
        println!("{:?}", (a.sin(), a.cos(), a.exp(), a.abs().ln(), a.abs().log2(), a.abs().powf(0.3), a.fract(), a.to_bits(), a.recip()));
        for &b in &v {
            let b = bb(b);
            println!("{:?}", (a + b, a - b, a * b, (a / b).is_nan() || a / b == 0.0, a.min(b), a.max(b), a.copysign(b), a.partial_cmp(&b), a.total_cmp(&b)));
            println!("{:?}", (a < b, a <= b, a > b, a >= b, a == b, a != b, (a % b).abs(), a.mul_add(b, 1.0).abs(), a.hypot(b)));
        }
    }
    println!("{:?} {:.3} {:e}", "3.25".parse::<$t>(), bb(2.0 as $t) / 3.0, bb(1234.5 as $t));
}}}
fn mixed(a: f32, b: i32, c: f64, d: u8, e: f32, f: [f32; 2], g: (f64, i32), h: f64, i: f64, j: f64, k: f64, l: f64, m: f64) -> f64 {
    a as f64 + b as f64 + c + d as f64 + e as f64 + f[0] as f64 * f[1] as f64 + g.0 * g.1 as f64 + h + i * 2.0 + j * 3.0 + k * 5.0 + l * 7.0 + m * 11.0
}
fn main() {
    go!(f32); go!(f64);
    println!("{}", mixed(1.5, 2, 3.5, 4, 5.5, [6.0, 7.0], (8.0, 9), bb(10.0), 11.0, 12.0, 13.0, 14.0, 15.0));
}
