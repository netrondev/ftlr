//! Constant strings as patterns.

struct K;
impl K {
    const KIND: &'static str = "kind";
}
const G: &'static str = "kind";
fn c(x: &str) -> i32 {
    match x {
        K::KIND => 1,
        _ => 2,
    }
}
fn d(x: &str) -> i32 {
    match x {
        G => 1,
        _ => 2,
    }
}
fn e(x: String) -> i32 {
    match x.as_ref() {
        G => 1,
        _ => 2,
    }
}
fn f(x: String) -> i32 {
    match x.as_ref() {
        K::KIND => 1,
        _ => 2,
    }
}
fn main() {
    println!(
        "{} {} {} {}",
        c("kind"),
        d("no"),
        e("kind".into()),
        f("a".into())
    );
}
