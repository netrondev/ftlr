//! A cast whose type comes from an associated type.

use std::fmt;
use std::marker::PhantomData;
trait CastTo {
    type Target;
}
impl<T> CastTo for T {
    type Target = T;
}
struct Own<T: ?Sized>(std::ptr::NonNull<T>);
impl<T: ?Sized> Own<T> {
    fn cast<U: CastTo>(self) -> Own<U::Target> {
        Own(self.0.cast())
    }
}
fn main() {
    let b = Box::leak(Box::new(5u32));
    let o = Own(std::ptr::NonNull::from(b));
    let p: Own<()> = o.cast::<()>();
    let q = p.cast::<u32>();
    println!("{}", unsafe { *q.0.as_ptr() });
    let _ = PhantomData::<u8>;
    let _: Option<fmt::Error> = None;
}
