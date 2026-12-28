//! Closures that outlive the function that made them.

use std::collections::HashSet;
struct Class {
    all: Vec<(u32, u32)>,
}
struct Dirty {
    changed: Vec<u32>,
    wipe: bool,
}
enum Either<A, B> {
    Left(A),
    Right(B),
}
impl<T, A: Iterator<Item = T>, B: Iterator<Item = T>> Iterator for Either<A, B> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        match self {
            Either::Left(a) => a.next(),
            Either::Right(b) => b.next(),
        }
    }
}
impl Dirty {
    fn pair<'a>(&'a self, c: &'a Class, m: &'a u32) -> Option<(&'a u32, &'a u32)> {
        if let Ok(k) = c.all.binary_search_by_key(m, |(_, m)| *m) {
            let (a, b) = &c.all[k];
            return Some((a, b));
        }
        None
    }
    fn iter<'a>(
        &'a self,
        c: &'a Class,
        last: &'a HashSet<(u32, u32)>,
    ) -> impl Iterator<Item = (&'a u32, &'a u32)> {
        (if self.wipe {
            Either::Left(c.all.iter().map(|(a, b)| (a, b)))
        } else {
            Either::Right(
                c.all
                    .iter()
                    .map(|(a, b)| (a, b))
                    .chain(self.changed.iter().filter_map(|m| self.pair(c, m))),
            )
        })
        .chain(last.iter().filter_map(|(_, m)| self.pair(c, m)))
    }
}
fn adder<'a>(x: &'a u32, l: &'a [u32], s: &'a str) -> impl Fn(u32) -> u32 + 'a {
    |k| add(x, k) + first(l) + len(s)
}
fn add(x: &u32, k: u32) -> u32 {
    x + k
}
fn first(l: &[u32]) -> u32 {
    l[0]
}
fn len(s: &str) -> u32 {
    s.len() as u32
}
fn dynamic<'a>(x: &'a u32, d: &'a dyn Fn(u32) -> u32) -> Box<dyn Fn() -> u32 + 'a> {
    Box::new(|| call(d, x))
}
fn call(d: &dyn Fn(u32) -> u32, x: &u32) -> u32 {
    d(*x)
}
#[inline(never)]
fn dirt() -> u64 {
    let mut a = [7u64; 200];
    for k in 1..200 {
        a[k] = std::hint::black_box(a[k - 1].wrapping_mul(3) ^ 1)
    }
    a[199]
}
fn main() {
    let c = Class {
        all: (0..50).map(|k| (k * 2, k * 3)).collect(),
    };
    let last: HashSet<_> = [(1, 9), (2, 10)].into();
    for wipe in [true, false] {
        let d = Dirty {
            changed: vec![3, 4, 30],
            wipe,
        };
        let i = d.iter(&c, &last);
        dirt();
        println!("{}", i.map(|x| x.0 + x.1).sum::<u32>());
    }
    let f = adder(&5, &[7, 8], "four");
    dirt();
    println!("{}", f(1));
    let g = dynamic(&3, &f);
    dirt();
    println!("{}", g());
}
