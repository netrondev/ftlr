//! A blanket impl for pointers next to one for a wrapper, through a `Box`.

use std::ops::Deref;
trait Ac<T> {
    fn load(&self) -> T;
}
trait Dy<T> {
    fn load(&self) -> T;
}
impl<T, A: Ac<T> + ?Sized, P: Deref<Target = A>> Ac<T> for P {
    fn load(&self) -> T {
        self.deref().load()
    }
}
struct Conv<D>(D);
impl<T, D> Ac<T> for Conv<D>
where
    D: Deref,
    D::Target: Dy<T>,
{
    fn load(&self) -> T {
        self.0.load()
    }
}
struct S(i32);
impl Dy<i32> for S {
    fn load(&self) -> i32 {
        self.0
    }
}
fn main() {
    println!("{}", Ac::load(&Conv(Box::new(S(8)))));
}
