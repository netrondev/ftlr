//! Whether types that contain each other can be sent, seen through specialized and conditional code.
use std::{cell::Cell, collections::BTreeMap, marker::PhantomData, rc::Rc, sync::Arc};
struct Probe<T>(PhantomData<T>);
trait No {
    fn is(&self) -> bool {
        false
    }
}
impl<T> No for Probe<T> {}
impl<T: Send> Probe<T> {
    fn is(&self) -> bool {
        true
    }
}
macro_rules! send { ($($t:ty),*) => { println!("{:?}", [$(Probe::<$t>(PhantomData).is()),*]) }; }
struct A(Option<Box<B>>, Vec<C>);
struct B(Vec<A>, Box<C>, Option<Arc<B>>);
struct C(Vec<A>, Option<Box<B>>, Vec<D>);
struct D(Box<[A]>, Box<[C]>);
struct X(Option<Box<Y>>, Vec<Z>);
struct Y(Vec<X>, Box<Z>);
struct Z(Vec<X>, Option<Box<Y>>, Vec<W>);
struct W(Box<[Z]>, Rc<u8>);
struct P<T>(Option<Box<Q<T>>>, Vec<T>);
struct Q<T>(Vec<P<T>>, Option<Box<R<T>>>);
struct R<T>(Box<[P<T>]>, Vec<Q<T>>, BTreeMap<u8, S<T>>);
struct S<T>(Vec<R<T>>, Cell<u8>);
struct M(*const M);
unsafe impl Send for M {}
struct N(Vec<M>, Option<Box<N>>, *const u8);
fn main() {
    send!(A, B, C, D);
    send!(X, Y, Z, W);
    send!(D, C, B, A);
    send!(W, Z, Y, X);
    send!(P<u8>, Q<u8>, R<u8>, S<u8>);
    send!(S<Rc<u8>>, R<Rc<u8>>, Q<Rc<u8>>, P<Rc<u8>>);
    send!(Arc<S<u8>>, &S<u8>, M, N, &A, &mut S<u8>);
}
