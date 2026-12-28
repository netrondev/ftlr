//! Destructors of fields when one of them panics.

use std::panic::*;
struct D(&'static str, bool);
impl Drop for D {
    fn drop(&mut self) {
        println!("drop {}", self.0);
        if self.1 {
            panic!("x")
        }
    }
}
struct T {
    a: D,
    b: D,
    c: D,
}
fn f(k: u32, c: bool) {
    let t = T {
        a: D("a", k == 0),
        b: D("b", k == 1),
        c: D("c", k == 2),
    };
    if c {
        let _x = t.b;
        println!("moved");
    }
    println!("end");
}
fn g(k: u32) {
    let mut x = D("old", k == 0);
    println!("{}", x.0);
    x = D("new", k == 1);
    println!("{}", x.0);
}
fn h(k: u32) {
    let mut t = (D("a", k == 0), D("b", k == 1));
    println!("{}", t.0.0);
    t.0 = D("n", k == 2);
    println!("{}", t.0.0);
}
fn main() {
    for k in 0..4 {
        println!("{k}");
        for c in [true, false] {
            let _ = catch_unwind(|| f(k, c));
        }
        let _ = catch_unwind(|| g(k));
        let _ = catch_unwind(|| h(k));
    }
}
