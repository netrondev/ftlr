//! Operators from macros, for values and references.

use std::cmp::Reverse;
use std::ops::*;
#[derive(Clone, Copy, Debug, PartialEq)]
struct N<T>(T);
macro_rules! ops {
    ($imp:ident, $m:ident, $ai:ident, $am:ident) => {
        impl<T: Copy + Add<Output = T>> $imp for N<T> {
            type Output = Self;
            fn $m(self, o: Self) -> Self {
                N(self.0.$m(o.0))
            }
        }
        impl<T: Copy + Add<Output = T>> $imp<&Self> for N<T> {
            type Output = N<T>;
            fn $m(self, o: &Self) -> Self::Output {
                self.$m(*o)
            }
        }
        impl<T: Copy + Add<Output = T> + $ai> $ai for N<T> {
            fn $am(&mut self, o: Self) {
                *self = (*self).$m(o);
            }
        }
    };
}
ops! {Add, add, AddAssign, add_assign}
fn key(a: f64, b: u32) -> impl Ord {
    (Reverse(b), a as i64)
}
fn id(p: *const ()) -> impl Eq {
    (p, show as fn(&(dyn ::std::fmt::Debug + 'static)) -> String)
}
#[derive(Debug, Clone, Copy)]
struct W;
impl W {
    const D: W = W;
}
fn width(s: &str) -> usize {
    s.chars()
        .rfold((0, W::D), |(sum, w), c| -> (usize, W) {
            (sum.wrapping_add_signed(isize::from(c as u8 as i8)), w)
        })
        .0
}
trait Pos {
    type Scalar: From<f32> + Copy + std::fmt::Debug;
}
impl Pos for u8 {
    type Scalar = f64;
}
fn weights<T: Pos>(v: &mut Vec<(u32, <T as Pos>::Scalar)>) {
    v.push((1, <T as Pos>::Scalar::from(1.5)))
}
fn show(e: &(dyn ::std::fmt::Debug + 'static)) -> String {
    format!("{e:?}")
}
fn main() {
    println!("{:?} {:?}", N(1) + &N(2), {
        let mut n = N(3);
        n += N(4);
        n
    });
    println!(
        "{} {}",
        key(1.0, 2) < key(1.0, 1),
        id(std::ptr::null()) == id(std::ptr::null())
    );
    println!("{}", width("ab"));
    let mut v = vec![];
    weights::<u8>(&mut v);
    println!("{v:?} {}", show(&3));
    println!(
        "{}",
        concat!("a", 1, 2.5, true, 'c', -3, stringify!(x + y), line!())
    );
}
