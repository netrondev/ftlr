// Integer arithmetic of every width on edge values, including 128 bits.
use std::hint::black_box as bb;
use std::hash::{DefaultHasher, Hash, Hasher};

macro_rules! ops {
    ($t:ident, $u:ident, $h:ident) => {{
        let vals: Vec<$t> = vec![0, 1, 2, 3, 7, 10, 63, 100, $t::MAX, $t::MIN, $t::MAX / 2, $t::MAX / 3, $t::MIN / 2 + 5,
            (0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c834u128 >> 3) as $t, (0x0123_4567_89ab_cdef_0011_2233_4455_6677u128) as $t];
        for &a in &vals {
            for &b in &vals {
                let (a, b) = (bb(a), bb(b));
                let n = (b as u32) % $t::BITS;
                let r = (
                    (a.wrapping_add(b), a.wrapping_sub(b), a.wrapping_mul(b), a.checked_div(b), a.checked_rem(b)),
                    (a.overflowing_add(b), a.overflowing_sub(b), a.overflowing_mul(b), a.checked_neg()),
                    (a.saturating_add(b), a.saturating_sub(b), a.saturating_mul(b), a.min(b), a.max(b), a.cmp(&b)),
                    (a & b, a | b, a ^ b, !a, a << n, a >> n, a.rotate_left(n), a.rotate_right(n)),
                    (a < b, a <= b, a == b, a != b, a.wrapping_pow(5), a.checked_shl(b as u32), a.wrapping_shr(b as u32)),
                    (a.checked_div_euclid(b), a.checked_rem_euclid(b), a.abs_diff(b), a.midpoint(b)),
                );
                r.hash(&mut $h);
                if a == vals[13] || b == vals[8] { println!("{} {a} {b} {r:?}", stringify!($t)); }
            }
            let a = bb(a);
            let r = (a.leading_zeros(), a.trailing_zeros(), a.count_ones(), a.swap_bytes(), a.reverse_bits(), a.leading_ones(), a.isqrt_or(), a.to_be_bytes());
            println!("{} {a} {r:?}", stringify!($t));
            println!("{:?}", (a as i8, a as u8, a as i16, a as u16, a as i32, a as u32, a as i64, a as u64, a as i128, a as u128, a as f32, a as f64));
            println!("{a:x} {a:#b} {a:e} {:?}", a.to_string().parse::<$t>());
        }
    }};
}
trait Isqrt { fn isqrt_or(self) -> u128; }
macro_rules! isq { ($($t:ident)*) => { $(impl Isqrt for $t { fn isqrt_or(self) -> u128 { if self as i128 >= 0 { self.isqrt() as u128 } else { 0 } } })* } }
isq!(i8 u8 i16 u16 i32 u32 i64 u64 i128 u128);

fn big_switch(x: u128) -> u32 {
    match x { 0 => 1, 5 => 2, 0x1_0000_0000_0000_0005 => 3, u128::MAX => 4, _ => 5 }
}
fn many(a: u128, b: u8, c: i128, d: u64, e: u128, f: i16, g: u128) -> u128 {
    a ^ b as u128 ^ c as u128 ^ d as u128 ^ e.rotate_left(9) ^ f as u128 ^ g.rotate_left(77)
}
fn main() {
    let mut h = DefaultHasher::new();
    ops!(i8, u8, h); ops!(u8, u8, h); ops!(i16, u16, h); ops!(u16, u16, h); ops!(i32, u32, h);
    ops!(u32, u32, h); ops!(i64, u64, h); ops!(u64, u64, h); ops!(i128, u128, h); ops!(u128, u128, h);
    println!("{:x}", h.finish());
    for x in [0, 5, 0x1_0000_0000_0000_0005, u128::MAX, 6] { print!("{} ", big_switch(bb(x))); }
    println!("{:x}", many(bb(1 << 100), 2, -3, 4, bb(5 << 70), -6, bb(7)));
    for n in 0..128 { print!("{:x} {:x} {:x},", bb(u128::MAX / 7) << n, bb(u128::MAX / 5) >> n, bb(i128::MIN / 3) >> n); }
    println!();
}
