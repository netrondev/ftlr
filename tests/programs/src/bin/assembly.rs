//! `global_asm!`, `naked_asm!` and `asm!`.

use std::arch::{asm, global_asm, naked_asm};
global_asm!(
    ".globl my_add",
    "my_add:",
    "  lea rax, [rdi + rsi]",
    "  ret"
);
global_asm!(
    ".globl my_sub\nmy_sub:\n movq %rdi, %rax\n subq %rsi, %rax\n ret",
    options(att_syntax)
);
global_asm!(
    ".globl calls_back",
    "calls_back:",
    "sub rsp, 8",
    "call given_back@PLT",
    "add rsp, 8",
    "add rax, 1",
    "ret"
);
unsafe extern "C" {
    fn my_add(a: u64, b: u64) -> u64;
    fn my_sub(a: u64, b: u64) -> u64;
    fn calls_back(a: u64) -> u64;
    static COUNT: u32;
    fn qsort(b: *mut i32, n: usize, s: usize, f: extern "C" fn(*const i32, *const i32) -> i32);
}
#[unsafe(no_mangle)]
extern "C" fn given_back(a: u64) -> u64 {
    println!("back {a}");
    a * 2
}
#[unsafe(export_name = "COUNT")]
static THE: u32 = 77;
#[unsafe(naked)]
extern "C" fn nk(a: u64, b: u64) -> u64 {
    naked_asm!("mov rax, rdi", "imul rax, rsi", "add rax, {k}", "jmp {f}", k = const 5 * 2, f = sym after)
}
extern "C" fn after() -> u64 {
    let r: u64;
    unsafe { asm!("", out("rax") r) };
    r
}
#[unsafe(naked)]
unsafe extern "C" fn nk2<const N: usize>() -> usize {
    naked_asm!("mov eax, {}", "ret", const N)
}
static HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
extern "C" fn early() {
    HITS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}
#[used]
#[unsafe(link_section = ".init_array")]
static INIT: extern "C" fn() = early;
extern "C" fn twice(x: u64) -> u64 {
    x * 2
}
extern "C" fn order(a: *const i32, b: *const i32) -> i32 {
    unsafe { (*a).cmp(&*b) as i32 }
}
static NUM: u64 = 0x1234;
fn mul(a: u64, b: u64) -> u128 {
    let (lo, hi): (u64, u64);
    unsafe {
        asm!("mul {}", in(reg) a, inlateout("rax") b => lo, lateout("rdx") hi, options(pure, nomem, nostack))
    };
    ((hi as u128) << 64) | lo as u128
}
fn main() {
    unsafe {
        println!(
            "{} {} {} {}",
            my_add(3, 4),
            my_sub(9, 4),
            calls_back(20),
            COUNT
        );
        println!(
            "{} {} {}",
            nk2::<7>(),
            nk2::<9>(),
            HITS.load(std::sync::atomic::Ordering::SeqCst)
        );
        let mut v = [5, 3, 9, 1];
        qsort(v.as_mut_ptr(), 4, 4, order);
        println!("{v:?}");
        println!("{:x}", mul(u64::MAX, 12345));
        let mut x: u64 = 3;
        asm!("add {0}, {1}", "shl {0}, {n}", inout(reg) x, in(reg) 5u64, n = const 2);
        println!("{x}");
        let y: u32;
        asm!("mov {0:e}, 5", "lea {0:e}, [{0:e} + {0:e}*2]", out(reg) y);
        println!("{y}");
        let b: u8;
        asm!("mov {}, 65", out(reg_byte) b);
        println!("{b}");
        let mut f = 2.0f64;
        asm!("addsd {0}, {1}", "sqrtsd {0}, {0}", inout(xmm_reg) f, in(xmm_reg) 7.0f64);
        println!("{f}");
        let mut g = 1.5f32;
        asm!("addss {0}, {0}", inout(xmm_reg) g);
        println!("{g}");
        let r: u64;
        asm!("call {f}", f = sym twice, in("rdi") 21u64, out("rax") r, clobber_abi("C"));
        println!("{r}");
        let r: u64;
        asm!("mov {0}, qword ptr [rip + {1}]", out(reg) r, sym NUM);
        println!("{r:x}");
        let mut n = 5u64;
        let mut acc = 1u64;
        asm!("2:", "imul {a}, {n}", "dec {n}", "jnz 2b", a = inout(reg) acc, n = inout(reg) n => _);
        println!("{acc}");
        let _ = &mut n;
        let s = "hello from syscall\n";
        let w: isize;
        std::io::Write::flush(&mut std::io::stdout()).unwrap();
        asm!("syscall", inlateout("rax") 1isize => w, in("rdi") 1, in("rsi") s.as_ptr(), in("rdx") s.len(), lateout("rcx") _, lateout("r11") _, options(nostack));
        println!("{w}");
        let buf = [1u32, 2, 3, 4];
        let mut out = [0u32; 4];
        asm!("movups {t}, [{i}]", "paddd {t}, {t}", "movups [{o}], {t}", t = out(xmm_reg) _, i = in(reg) buf.as_ptr(), o = in(reg) out.as_mut_ptr());
        println!("{out:?}");
        let p: u16;
        let q: u64;
        asm!("mov {0:x}, 0x1234", "xor {1:e}, {1:e}", "mov {1:l}, {0:h}", out(reg_abcd) p, out(reg_abcd) q);
        println!("{p:x} {q:x}");
        asm!(concat!("no", "p"), "/* {{}} */ nop");
        asm!("movl $7, {0:e}", out(reg) x, options(att_syntax));
        println!("{}", x as u32);
        let z: u64;
        asm!("push rbx", "mov rbx, 9", "mov {}, rbx", "pop rbx", out(reg) z);
        println!("{z} {}", nk(3, 4));
    }
}
