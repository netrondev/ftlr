//! `break` and `return` where a value is expected.

use std::ops::Add;
struct S;
impl<T> Add<T> for S {
    type Output = bool;
    fn add(self, _: T) -> bool {
        false
    }
}
#[derive(Debug)]
struct E;
#[allow(unreachable_code)]
fn a() -> bool {
    let t = || {
        let v = loop {
            if !(S + break 1 == 1) {
                return Err(E);
            }
        };
        Ok(v)
    };
    t().unwrap()
}
#[allow(unreachable_code)]
fn b() -> bool {
    loop {
        let _x = S + return 1 == 1;
    }
}
fn main() {
    println!("{} {}", a(), b());
}
