//! A program that is started by C's rules, as those for fuzzing are.
#![no_main]

#[unsafe(no_mangle)]
extern "C" fn main(count: core::ffi::c_int, _: *const *const u8) -> core::ffi::c_int {
    println!("started with {count}");
    3
}
