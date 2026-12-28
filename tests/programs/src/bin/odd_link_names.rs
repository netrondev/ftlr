//! Names of symbols with marks and quotes.

core::arch::global_asm!(
    ".globl \"my.odd name\"",
    "\"my.odd name\":",
    "mov eax, 41",
    "ret",
    ".globl plain_one",
    "plain_one:",
    "mov eax, 42",
    "ret"
);
unsafe extern "C" {
    #[link_name = ::core::concat!("\x01", "\"my.odd name\"")]
    unsafe fn a() -> i32;
}
unsafe extern "C" {
    #[link_name = "\x01plain_one"]
    unsafe fn b() -> i32;
    #[link_name = core::concat!("plain", '_', "one")]
    unsafe fn c() -> i32;
}
pub static ALL: [unsafe extern "C" fn() -> i32; 2] = [b, c];
fn main() {
    unsafe {
        println!("{} {}", b(), c());
        println!("{:?}", ALL.map(|f| f()));
    }
}
