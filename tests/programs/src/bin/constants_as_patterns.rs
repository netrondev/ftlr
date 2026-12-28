//! Constants with reference types as patterns.

struct K;
impl K {
    pub const KIND: &'static str = "kind";
    const REPR: &[usize] = &[1, 2];
}
fn a<S: AsRef<str>>(k: S) -> i32 {
    match k.as_ref() {
        K::KIND => 1,
        _ => 2,
    }
}
fn b(v: impl Iterator<Item = usize>) -> i32 {
    let v = v.collect::<Vec<_>>();
    match &*v {
        K::REPR => 1,
        _ => 2,
    }
}
fn main() {
    println!(
        "{} {} {} {}",
        a("kind"),
        a("no"),
        b([1, 2].into_iter()),
        b([1].into_iter())
    );
}
