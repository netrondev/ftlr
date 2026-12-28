//! Implementations that are chosen by `Send`, `Sync`, `Unpin` and the like.
use std::cell::{Cell, RefCell};
use std::marker::{PhantomData, PhantomPinned};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};
struct W<T: ?Sized>(PhantomData<T>);
trait No {
    fn send(&self) -> bool {
        false
    }
    fn sync(&self) -> bool {
        false
    }
    fn unpin(&self) -> bool {
        false
    }
}
impl<T: ?Sized> No for W<T> {}
impl<T: ?Sized + Send> W<T> {
    fn send(&self) -> bool {
        true
    }
}
impl<T: ?Sized + Sync> W<T> {
    fn sync(&self) -> bool {
        true
    }
}
impl<T: ?Sized + Unpin> W<T> {
    fn unpin(&self) -> bool {
        true
    }
}
macro_rules! show { ($($t:ty),* $(,)?) => { $(println!("{}: {} {} {}", stringify!($t), W::<$t>(PhantomData).send(), W::<$t>(PhantomData).sync(), W::<$t>(PhantomData).unpin());)* } }
struct List {
    next: Option<Box<List>>,
    v: u8,
}
struct RcList {
    next: Option<Box<RcList>>,
    v: Rc<u8>,
}
struct Forced(*mut u8);
unsafe impl Send for Forced {}
struct If<T>(*const T);
unsafe impl<T: Sync> Send for If<T> {}
enum En {
    A(u8),
    B { x: Cell<u8> },
}
trait Obj {}
trait SendObj: Send {}
struct Pin_(PhantomPinned);
// As the crate `static_assertions` does it.
macro_rules! not_send {
    ($x:ty) => {
        const _: fn() = || {
            trait Amb<A> {
                fn some_item() {}
            }
            impl<T: ?Sized> Amb<()> for T {}
            struct Invalid;
            impl<T: ?Sized + Send> Amb<Invalid> for T {}
            let _ = <$x as Amb<_>>::some_item;
        };
    };
}
not_send!(Rc<u8>);
not_send!(*const u8);
not_send!(MutexGuard<'static, u8>);
fn main() {
    show!(
        u8,
        String,
        Rc<u8>,
        Arc<u8>,
        Arc<Cell<u8>>,
        Cell<u8>,
        RefCell<String>,
        Mutex<Cell<u8>>,
        Mutex<Rc<u8>>,
        *const u8,
        &'static u8,
        &'static Cell<u8>,
        &'static mut Cell<u8>
    );
    show!(
        List,
        RcList,
        Forced,
        If<u8>,
        If<Cell<u8>>,
        En,
        Box<dyn Obj>,
        Box<dyn Obj + Send>,
        Box<dyn SendObj>,
        dyn Obj + Sync,
        Pin_,
        Box<Pin_>,
        MutexGuard<'static, u8>,
        [Rc<u8>; 2],
        (u8, Cell<u8>),
        fn(Rc<u8>),
        PhantomData<Rc<u8>>,
        Vec<Cell<u8>>,
        std::vec::IntoIter<Rc<u8>>,
        std::thread::JoinHandle<u8>
    );
}
