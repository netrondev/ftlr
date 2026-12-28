//! `IntoIterator` for references in bounds.

use std::iter::Take;
struct W<'a>(&'a str);
impl<'a, 'b> IntoIterator for &'a W<'b> {
    type Item = char;
    type IntoIter = std::str::Chars<'b>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.chars()
    }
}
fn common<'a, 'b, I1, I2, E1, E2>(a: &'a I1, b: &'b I2) -> usize
where
    &'a I1: IntoIterator<Item = E1>,
    &'b I2: IntoIterator<Item = E2>,
    E1: PartialEq<E2>,
{
    a.into_iter()
        .take(4)
        .zip(b)
        .take_while(|(x, y)| x == y)
        .count()
}
trait Many<'a, T: 'a>: Iterator<Item = &'a T> {
    fn n(&self) -> usize;
}
impl<'a, T> Many<'a, T> for std::slice::Iter<'a, T> {
    fn n(&self) -> usize {
        self.len()
    }
}
struct No<T: ?Sized>(std::mem::ManuallyDrop<T>);
impl<T> No<T> {
    fn new(t: T) -> Self {
        No(std::mem::ManuallyDrop::new(t))
    }
}
impl<T: ?Sized> std::ops::Deref for No<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T: ?Sized> std::ops::DerefMut for No<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}
struct It<'a, T> {
    inner: Box<No<dyn Many<'a, T> + 'a>>,
}
impl<'a, T> Iterator for It<'a, T> {
    type Item = &'a T;
    fn next(&mut self) -> Option<&'a T> {
        self.inner.next()
    }
}
fn it<T>(v: &[T]) -> It<'_, T> {
    It {
        inner: Box::new(No::new(v.iter())),
    }
}
fn main() {
    println!("{}", common(&W("hello"), &W("help")));
    let v = [1, 2, 3];
    let i = it(&v);
    println!("{}", i.inner.n());
    println!("{:?}", i.map(|x| x * 2).collect::<Vec<_>>());
    let _: Option<Take<std::str::Chars>> = None;
}
