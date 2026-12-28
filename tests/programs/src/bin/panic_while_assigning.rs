//! A destructor that panics when its value is replaced.

struct D(u32);
impl Drop for D {
    #[inline(never)]
    fn drop(&mut self) {
        if self.0 == 1 {
            panic!();
        }
    }
}
#[inline(never)]
fn zzset(p: &mut D, d: D) {
    *p = d;
}
fn main() {
    let mut d = D(1);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| zzset(&mut d, D(2))));
    println!("{}", d.0);
}
