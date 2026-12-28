//! The same in the arguments of a call.

use std::ops::Add;
struct S;
impl<T> Add<T> for S {
    type Output = bool;
    fn add(self, _: T) -> bool {
        false
    }
}
#[derive(Debug)]
struct E(&'static str);
pub trait Bool: Sized {
    fn not(self) -> bool;
}
impl Bool for bool {
    fn not(self) -> bool {
        !self
    }
}
impl Bool for &bool {
    fn not(self) -> bool {
        !*self
    }
}
fn not(c: impl Bool) -> bool {
    c.not()
}
#[allow(unreachable_code)]
fn a() -> bool {
    let t = || {
        let v = loop {
            if not(S + break 1 == 1) {
                return Err(E("x"));
            }
        };
        Ok(v)
    };
    t().unwrap()
}
fn main() {
    println!("{}", a());
}
