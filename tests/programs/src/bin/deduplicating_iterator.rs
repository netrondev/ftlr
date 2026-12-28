//! An iterator like the one that builds a `BTreeMap`.

use std::iter::Peekable;
struct D<K, V, I: Iterator<Item = (K, V)>> {
    iter: Peekable<I>,
}
impl<K: Eq, V, I: Iterator<Item = (K, V)>> Iterator for D<K, V, I> {
    type Item = (K, V);
    fn next(&mut self) -> Option<(K, V)> {
        loop {
            let next = match self.iter.next() {
                Some(next) => next,
                None => return None,
            };
            let peeked = match self.iter.peek() {
                Some(peeked) => peeked,
                None => return Some(next),
            };
            if next.0 != peeked.0 {
                return Some(next);
            }
        }
    }
}
fn push<I: Iterator<Item = (i32, char)>>(i: I, length: &mut usize) {
    for (k, v) in i {
        println!("{k} {v}");
        *length += 1;
    }
}
struct B {
    root: Option<Box<i32>>,
    length: usize,
    a: std::mem::ManuallyDrop<()>,
}
fn build<I: IntoIterator<Item = (i32, char)>>(i: I) -> B {
    let root = Box::new(3);
    let mut length = 0;
    push(
        D {
            iter: i.into_iter().peekable(),
        },
        &mut length,
    );
    B {
        root: Some(root),
        length,
        a: std::mem::ManuallyDrop::new(()),
    }
}
fn main() {
    let b = build(vec![(1, 'a'), (1, 'b'), (2, 'c'), (3, 'd')]);
    println!("{} {:?}", b.length, b.root);
    let _ = b.a;
    let mut v: Vec<(i32, char)> = [(3, 'x'), (1, 'y')].into_iter().collect();
    println!("{} {}", v.len(), v.is_empty());
    v.sort_by(|a, b| a.0.cmp(&b.0));
    println!("{:?}", v);
    println!("{:?} {:?}", 1e-4f64 as f32, 1e-3);
}
