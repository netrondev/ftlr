//! `global_asm!` with functions, statics and constants.

use std::arch::{asm, global_asm};
fn helper() -> u32 {
    41
}
static K: u32 = 1;
global_asm!(".globl cz6_go", "cz6_go:", "sub rsp, 8", "call {h}", "add eax, [rip + {k}]", "add eax, {n}", "add rsp, 8", "ret", h = sym helper_c, k = sym K, n = const 3 + 4);
extern "C" fn helper_c() -> u32 {
    helper()
}
unsafe extern "C" {
    fn cz6_go() -> u32;
}
extern "C" fn tgt() {}
fn main() {
    println!("{}", unsafe { cz6_go() });
    let mut r: u64;
    unsafe { asm!("lea {r}, [rip + 2f]", "jmp 2f", "nop", "2:", "mov {r}, 5", r = out(reg) r) };
    println!("{r}");
    let _ = tgt;
}
