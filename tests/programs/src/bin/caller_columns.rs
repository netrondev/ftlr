//! `Location::caller` of methods, functions and closures.

use std::panic::Location;
struct A(u32);
impl A {
    #[track_caller]
    fn at(&self) -> u32 {
        Location::caller().column() * 1000 + Location::caller().line()
    }
    #[track_caller]
    fn it(self) -> A {
        println!("{}", self.at());
        println!("{}", Location::caller().column());
        self
    }
    #[track_caller]
    fn new(x: &A) -> Result<A, u32> {
        println!("{}", Location::caller().column());
        Err(x.0)
    }
}
#[track_caller]
fn free<T>(_: T) -> u32 {
    Location::caller().column()
}
fn main() {
    println!("{} {} {}", A(1).at(), free(1), free::<u32>(2));
    let a = A(2).it().it().it();
    let e = A::new(&a).unwrap_or(A(3));
    println!("{}", e.at());
}
