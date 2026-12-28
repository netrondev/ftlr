//! Trait objects as pointers: shown, hashed, and cast by their type.

use std::any::TypeId;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicPtr, Ordering};
pub trait Sub: 'static {
    fn go(&self) {}
    unsafe fn raw(&self, id: TypeId) -> Option<NonNull<()>> {
        if id == TypeId::of::<Self>() {
            Some(NonNull::from(self).cast())
        } else {
            None
        }
    }
}
struct A;
impl Sub for A {}
struct M;
pub trait Cs: Sync {
    fn metadata(&self) -> &M;
}
struct B;
impl Cs for B {
    fn metadata(&self) -> &M {
        &M
    }
}
struct Id(&'static dyn Cs);
impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Identifier({:p})", self.0)
    }
}
impl Hash for Id {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.0 as *const dyn Cs).hash(state)
    }
}
impl PartialEq for Id {
    fn eq(&self, o: &Id) -> bool {
        core::ptr::eq(
            self.0 as *const _ as *const (),
            o.0 as *const _ as *const (),
        )
    }
}
struct Reg {
    next: AtomicPtr<Reg>,
}
fn main() {
    let a = &A as &dyn Sub;
    a.go();
    let p = a as *const dyn Sub;
    let s = format!("{p:?} {p:p}");
    println!("{}", s.len() > 5);
    let b: &'static dyn Cs = &B;
    b.metadata();
    println!("{}", format!("{:?}", Id(b)).len() > 9);
    println!("{}", unsafe { a.raw(TypeId::of::<u8>()) }.is_none());
    let mut h = std::hash::DefaultHasher::new();
    Id(b).hash(&mut h);
    assert_eq!(Id(b), Id(b));
    let r = Reg {
        next: AtomicPtr::new(std::ptr::null_mut()),
    };
    println!("{:?}", r.next.load(Ordering::Relaxed));
    assert_eq!(p, p);
    let n: NonNull<dyn Sub> = NonNull::from(a);
    println!("{}", format!("{n:?}").len() > 3);
}
