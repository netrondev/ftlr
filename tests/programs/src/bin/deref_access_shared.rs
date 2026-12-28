//! Associated types and methods found through several pointers.

use std::{
    ops::Deref,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
pub trait Access<T> {
    type Guard: Deref<Target = T>;
    fn load(&self) -> Self::Guard;
}
impl<T, A: Access<T> + ?Sized, P: Deref<Target = A>> Access<T> for P {
    type Guard = A::Guard;
    fn load(&self) -> Self::Guard {
        self.deref().load()
    }
}
struct K(u8);
impl Access<u8> for K {
    type Guard = Box<u8>;
    fn load(&self) -> Box<u8> {
        Box::new(self.0)
    }
}
pub trait Named {
    fn name(&self) -> u8;
}
impl<P: Deref> Named for P
where
    P::Target: Named,
{
    fn name(&self) -> u8 {
        (**self).name()
    }
}
struct Q;
impl Q {
    fn name(&self) -> u32 {
        77
    }
}
impl Named for K {
    fn name(&self) -> u8 {
        self.0
    }
}
fn main() {
    let c = Arc::new(AtomicUsize::new(3));
    println!("{} {}", c.load(Ordering::Relaxed), *Arc::new(K(9)).load());
    println!("{} {}", Arc::new(Q).name(), Box::new(K(4)).name());
}
