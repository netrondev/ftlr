//! Closures that run when a value goes, and patterns.

use std::ops::{Deref, DerefMut, Index};
struct Guard<T, D, F>
where
    F: FnMut(&D, &mut T),
{
    value: T,
    data: D,
    f: F,
}
impl<T, D, F> Drop for Guard<T, D, F>
where
    F: FnMut(&D, &mut T),
{
    fn drop(&mut self) {
        (self.f)(&self.data, &mut self.value)
    }
}
fn guard(n: &mut u32) {
    let mut g = Guard {
        value: n,
        data: 3usize,
        f: move |&len, s| {
            **s = len as u32;
        },
    };
    g.data += 1;
}
fn one(x: u8) -> u8 {
    x + 1
}
fn two(x: u8) -> u8 {
    x + 2
}
fn pick(b: bool) -> Box<dyn Fn(u8) -> u8> {
    Box::new(if b { one } else { two })
}
struct V<T> {
    v: Vec<T>,
}
macro_rules! mirrored { ($(fn $n:ident($s:ident : $t:ty) -> $r:ty;)*) => { $(fn $n($s: $t) -> $r { &$s.v })* } }
impl<T> Deref for V<T> {
    type Target = [T];
    mirrored! { fn deref(self: &Self) -> &Self::Target; }
}
impl<T> DerefMut for V<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.v
    }
}
impl<T> Index<usize> for V<T> {
    type Output = T;
    fn index(&self, k: usize) -> &T {
        &self.deref()[k]
    }
}
impl<T: PartialEq> PartialEq for V<T> {
    fn eq(&self, o: &Self) -> bool {
        **self == **o
    }
}
impl<T: PartialOrd> PartialOrd for V<T> {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        (**self).partial_cmp(o)
    }
    fn lt(&self, o: &Self) -> bool {
        (**self).lt(o)
    }
}
fn main() {
    let mut n = 0;
    guard(&mut n);
    println!("{n} {} {}", pick(true)(1), pick(false)(1));
    let (a, b) = (V { v: vec![1, 2] }, V { v: vec![1, 3] });
    println!("{} {:?} {}", a[1], a.partial_cmp(&b), a < b);
}
