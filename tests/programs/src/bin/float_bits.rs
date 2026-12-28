//! Generic code for the bits of numbers.

trait Int: Copy + std::fmt::Debug + std::ops::BitAnd<Output = Self> {
    const ONE: Self;
}
impl Int for u64 {
    const ONE: u64 = 1;
}
impl Int for u32 {
    const ONE: u32 = 1;
}
trait Number: Copy {
    const N: bool;
}
impl Number for f64 {
    const N: bool = true;
}
impl Number for f32 {
    const N: bool = true;
}
trait Float: Number {
    type Unsigned: Int;
    const S: Self::Unsigned;
    const H: Self::Unsigned;
    const C: Self::Unsigned;
    fn bits(self) -> Self::Unsigned;
    fn h(self) -> bool
    where
        Self::Unsigned: PartialEq,
    {
        let b = self.bits() & Self::H;
        b == Self::H
    }
}
macro_rules! masks {
    (f => $float:ty, s => $s:literal, h => $h:literal,) => {
        const S: <$float>::Unsigned = $s;
        const H: <$float>::Unsigned = $h;
        const C: <$float>::Unsigned = $h << 1;
    };
}
macro_rules! im { ($($t:tt $u:tt)*) => { $(impl Number2 for $t { fn two() -> Self { 2.0 } })* } }
trait Number2 {
    fn two() -> Self;
}
im! { f32 u32 f64 u64 }
impl Float for f64 {
    type Unsigned = u64;
    masks! { f => Self, s => 0x8000000000000000, h => 0x0010000000000000, }
    fn bits(self) -> u64 {
        self.to_bits()
    }
}
impl Float for f32 {
    type Unsigned = u32;
    masks! { f => Self, s => 0x80000000, h => 0x00800000, }
    fn bits(self) -> u32 {
        self.to_bits()
    }
}
fn main() {
    println!(
        "{:x} {:x} {:x} {} {}",
        f64::H,
        <f32 as Float>::H,
        <f64 as Float>::C,
        1.5f64.h(),
        f64::two() + f32::two() as f64
    );
    println!("{:x}", <f64 as Float>::S);
}
