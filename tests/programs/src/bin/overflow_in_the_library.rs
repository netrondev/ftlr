//! Arithmetic in functions of the library, which is checked as that of the program is.

use std::hint::black_box as bb;
use std::panic::catch_unwind as cu;
use std::ops::*;
fn add<T: Add<Output = T>>(a: T, b: T) -> T { a + b }
fn sub<T: Sub<Output = T>>(a: T, b: T) -> T { a - b }
fn shl<T: Shl<u32, Output = T>>(a: T, b: u32) -> T { a << b }
fn neg<T: Neg<Output = T>>(a: T) -> T { -a }
fn aa<T: AddAssign>(mut a: T, b: T) -> T { a += b; a }
macro_rules! t { ($($e:expr),* $(,)?) => { $(println!("{} {:?}", stringify!($e), cu(|| $e).map_err(|e| e.downcast_ref::<&str>().map(|s| s.to_string()).or(e.downcast_ref::<String>().cloned())));)* } }
fn main() {
    std::panic::set_hook(Box::new(|i| println!("  {}", i.location().unwrap().file().rsplit('/').next().unwrap())));
    t!(
        [200u8, 100].iter().sum::<u8>(), [200u8, 100].iter().product::<u8>(), [1u8, 100].iter().sum::<u8>(),
        bb(200u8).pow(2), bb(i32::MIN).abs(), &bb(255u8) + &1, add(bb(255u8), 1), add(bb(254u8), 1), sub(bb(0u32), 1), shl(bb(1u8), 9), neg(bb(i8::MIN)),
        aa(bb(255u8), 1), bb(200u8).next_power_of_two(), (254u8..).take(5).count(), (254u8..).take(5).map(|x| x as u32).sum::<u32>(),
        vec![250u8; 3].into_iter().sum::<u8>(), add(bb(1.5f32), 1.0), bb(255u8).wrapping_add(1), bb(5u8).pow(2), Some(1u8).into_iter().chain([255]).sum::<u8>(),
        bb(i64::MIN).div_euclid(-1), bb(i64::MIN).rem_euclid(-1), bb(i32::MIN).isqrt(), bb(i32::MIN).signum(), (0..3u8).map(|x| x * 100).sum::<u8>(),
        [1u64, u64::MAX].iter().copied().sum::<u64>(), [1u128, u128::MAX].iter().sum::<u128>(),
    );
}
