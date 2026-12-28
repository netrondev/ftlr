//! `cfg` on parts of a tuple, and functions in functions.

use std::fmt::Write as _;
// A cfg on elements of a tuple.
fn tup() -> impl std::fmt::Debug {
    (
        1,
        #[cfg(all())]
        "a",
        #[cfg(any())]
        "b",
        (
            2,
            #[cfg(any())]
            'x',
            #[cfg(not(any()))]
            'y',
        ),
        #[cfg(any())]
        3,
    )
}
// The trait of the impl around a function in a function.
struct R(u32);
impl core::fmt::Debug for R {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        fn imp(x: &[u32], f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            for y in x {
                y.fmt(f)?;
                f.write_str(",")?;
            }
            write!(f, "]")
        }
        imp(&[self.0, 7], f)
    }
}
// Bounds on associated types of associated types.
trait NoFx {}
impl NoFx for () {}
trait Dyb {
    type Fx;
    fn go(self) -> Self::Fx;
}
trait Bu: Dyb {}
impl Dyb for u8 {
    type Fx = ();
    fn go(self) {}
}
impl Bu for u8 {}
trait Ex {
    type Out: Bu<Fx: NoFx>;
    fn ex(x: u8) -> Option<Self::Out>;
}
impl Ex for R {
    type Out = u8;
    fn ex(x: u8) -> Option<u8> {
        Some(x)
    }
}
fn ins<B: Bu<Fx: NoFx>>(v: Vec<B>) -> usize {
    v.len()
}
fn sys<C: Ex>() -> usize {
    let mut v = vec![];
    if let Some(c) = C::ex(3) {
        v.push(c)
    }
    ins(v)
}
trait Eq2 {}
impl Eq2 for u32 {}
trait SIt: Iterator<Item: Eq2> {}
impl SIt for std::vec::IntoIter<u32> {}
trait Set: IntoIterator<IntoIter: SIt> {}
impl<T: IntoIterator<IntoIter: SIt>> Set for T {}
fn from<T: Eq2, I: Set<Item = T>>(i: I) -> Vec<T> {
    Vec::from_iter(i)
}
fn spl<I: Set<Item = u32>>(v: &mut Vec<u32>, i: I) -> usize {
    v.splice(1..2, i).count()
}
fn main() {
    println!("{:?} {:?} {}", tup(), R(5), sys::<R>());
    let mut v = from(vec![1u32, 2, 3]);
    println!("{} {v:?}", spl(&mut v, vec![8, 9]));
    let mut s = String::new();
    write!(s, "k").unwrap();
    println!("{s}");
}
