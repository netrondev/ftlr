//! Documentation and attributes as input of macros.

macro_rules! div {
    () => {
        "add {0:r}, {1:r}"
    };
}
macro_rules! docs { (#[doc = r" SAFETY:"] $($(#[$a:meta])* $m:ident!$t:tt;)*) => { $($(#[$a])* $m!$t;)* } }
fn d() {
    docs! { /// SAFETY:
    /// more
    println!("in docs"); }
}
fn main() {
    d();
    let mut a = 3u64;
    unsafe { std::arch::asm!(div!(), inout(reg) a, in(reg) 4u64) };
    println!("{a}");
}
