//! An error type behind a table of functions, as `anyhow` has it.

use std::fmt::{self, Debug, Display};
use std::marker::PhantomData;
use std::ptr::NonNull;
pub trait CastTo {
    type Target;
}
impl<T> CastTo for T {
    type Target = T;
}
#[repr(transparent)]
pub struct Ref<'a, T>
where
    T: ?Sized,
{
    pub ptr: NonNull<T>,
    lifetime: PhantomData<&'a T>,
}
impl<'a, T> Ref<'a, T>
where
    T: ?Sized,
{
    pub fn new(ptr: &'a T) -> Self {
        Ref {
            ptr: NonNull::from(ptr),
            lifetime: PhantomData,
        }
    }
    pub fn cast<U: CastTo>(self) -> Ref<'a, U::Target> {
        Ref {
            ptr: self.ptr.cast(),
            lifetime: PhantomData,
        }
    }
    pub unsafe fn deref(self) -> &'a T {
        unsafe { &*self.ptr.as_ptr() }
    }
}
#[repr(C)]
pub struct ErrorImpl<E = ()> {
    vtable: &'static VTable,
    handler: Option<u8>,
    _object: E,
}
pub struct VTable {
    get: unsafe fn(Ref<ErrorImpl>) -> Ref<dyn Debug>,
}
#[repr(transparent)]
pub struct MessageError<M>(pub M);
impl<M> Debug for MessageError<M>
where
    M: Display + Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Debug::fmt(&self.0, f)
    }
}
impl<E> Debug for ErrorImpl<E>
where
    E: Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "impl {:?}", self._object)
    }
}
unsafe fn get<E: Debug + 'static>(e: Ref<ErrorImpl>) -> Ref<dyn Debug> {
    let p = e.cast::<ErrorImpl<E>>();
    let r: &dyn Debug = unsafe { p.deref() };
    Ref::new(r)
}
fn make<E: Debug + 'static>(e: E) -> Box<ErrorImpl<E>> {
    let v: &'static VTable = const { &VTable { get: get::<E> } };
    Box::new(ErrorImpl {
        vtable: v,
        handler: None,
        _object: e,
    })
}
fn show<E: Debug + 'static>(e: E) {
    let b = make(e);
    let r = Ref::new(&*b).cast::<ErrorImpl>();
    let d = unsafe { ((*r.ptr.as_ptr()).vtable.get)(r) };
    println!("{:?}", unsafe { d.deref() });
}
fn main() {
    show("a");
    show(String::from("b"));
    show(MessageError("c"));
    show(MessageError(String::from("d")));
    show(7);
}
