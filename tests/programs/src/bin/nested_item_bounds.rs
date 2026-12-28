//! Bounds on the items of the iterator of a type.

trait Eq2 {}
impl Eq2 for u32 {}
trait SIt: Iterator<Item: Eq2> {}
impl SIt for std::vec::IntoIter<u32> {}
trait Set: IntoIterator<IntoIter: SIt> {}
impl<T: IntoIterator<IntoIter: SIt>> Set for T {}
fn from<T: Eq2, I: Set<Item = T>>(i: I) -> Vec<T> {
    Vec::from_iter(i)
}
fn main() {
    println!("{:?}", from(vec![1u32]).len());
}
