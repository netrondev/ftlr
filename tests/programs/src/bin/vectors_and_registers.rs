//! Unaligned vectors, and assembly that calls a function.

use std::arch::x86_64::*;
#[inline(never)]
fn cast<T: Copy, U>(x: T) -> U {
    unsafe { std::mem::transmute_copy(&x) }
}
#[target_feature(enable = "avx,avx2")]
unsafe fn go(v: &[u8]) -> [u8; 32] {
    unsafe { cast(_mm256_lddqu_si256(v.as_ptr().add(1) as *const _)) }
}
unsafe extern "C" fn dbl() {
    std::arch::asm!("add eax, eax")
}
unsafe fn call(x: u32, f: unsafe extern "C" fn()) -> u32 {
    let r: u32;
    unsafe {
        std::arch::asm! { "lea rcx, [rip + 2f]", "mov {r:e}, eax", "add {r:e}, eax", "jmp {f}", "2:", f = in(reg) f, r = out(reg) r, in("rax") cast::<_, u64>((x, 0u32)), lateout("rcx") _, };
    }
    r
}
fn main() {
    let v: Vec<u8> = (0..40).collect();
    println!("{:?}", unsafe {
        cast::<_, [u8; 16]>(_mm_lddqu_si128(v.as_ptr().add(3) as *const _))
    });
    if is_x86_feature_detected!("avx2") {
        println!("{:?}", unsafe { go(&v) });
    }
    let _ = (
        dbl as unsafe extern "C" fn(),
        call as unsafe fn(u32, unsafe extern "C" fn()) -> u32,
    );
    println!("{}", std::env::consts::ARCH);
}
