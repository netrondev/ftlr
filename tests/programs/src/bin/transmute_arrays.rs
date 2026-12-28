//! Arrays that change their type, with checks in constants.

use std::ops::Neg;
struct S<A, B>(std::marker::PhantomData<(A, B)>);
impl<A, B> S<A, B> {
    const EQ: () = {
        if size_of::<A>() != size_of::<B>() {
            panic!("x")
        }
    };
}
const unsafe fn tr<A, B>(a: A) -> B {
    let () = S::<A, B>::EQ;
    let r = unsafe { std::mem::transmute_copy(&a) };
    std::mem::forget(a);
    r
}
trait Len {
    type Arr<T>;
    const N: usize;
}
struct U4;
impl Len for U4 {
    type Arr<T> = [T; 4];
    const N: usize = 4;
}
struct G<T, N: Len>(N::Arr<T>);
trait IntoLen {
    type L: Len;
}
struct C<const N: usize>;
impl IntoLen for C<4> {
    type L = U4;
}
impl<T, N: Len, const K: usize> From<[T; K]> for G<T, N>
where
    C<K>: IntoLen<L = N>,
{
    fn from(a: [T; K]) -> Self {
        unsafe { tr(a) }
    }
}
impl<T, N: Len, const K: usize> From<G<T, N>> for [T; K]
where
    C<K>: IntoLen<L = N>,
{
    fn from(a: G<T, N>) -> Self {
        unsafe { tr(a) }
    }
}
fn main() {
    let g = G::from([1, 2, 3, 4]);
    let b: [i8; 4] = g.into();
    println!("{b:?} {}", 5i32.neg());
}
