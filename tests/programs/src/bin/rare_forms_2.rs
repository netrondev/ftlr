//! Discriminants from other variants and with 128 bits, bounds on parts of `impl Trait`, and other rare forms.

use std::any::TypeId;
use std::fmt::Debug;
use std::iter::Sum;
use std::mem::{discriminant, size_of};
use std::ops::{Add, Index};

#[derive(PartialEq, Eq, Debug, Clone, Copy, PartialOrd, Ord, Hash)]
#[repr(u128)]
enum Wide {
    A = 1,
    B = 1 << 100,
    C,
    D = u128::MAX,
}
#[derive(PartialEq, Debug, Clone)]
#[repr(i128)]
enum Signed {
    Boxed(Box<u64>) = -5,
    Number(usize) = u64::MAX as i128 + 1,
    Name(String, u8) = i128::MIN,
}
#[derive(Clone, Copy)]
#[repr(u128)]
enum Only {
    X = 7 << 70,
}
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
enum Chain {
    First = 3,
    Second = Chain::First as u8 * 2,
    Third = Chain::Second as u8 + Chain::First as u8,
}
fn wide() {
    let all = [Wide::A, Wide::B, Wide::C, Wide::D];
    for a in all {
        let name = match a {
            Wide::A => "a",
            Wide::B => "b",
            Wide::C => "c",
            Wide::D => "d",
        };
        println!(
            "{name} {a:?} {} {} {:?}",
            a as u128,
            a as u8,
            all.map(|b| a.cmp(&b))
        );
    }
    println!(
        "{} {} {}",
        size_of::<Wide>(),
        size_of::<Option<Wide>>(),
        size_of::<Signed>()
    );
    println!("{:?}", [Some(Wide::A), None, Some(Wide::D)]);
    let all = [
        Signed::Boxed(Box::new(1)),
        Signed::Number(2),
        Signed::Name("x".into(), 3),
    ];
    for a in &all {
        println!(
            "{a:?} {:?}",
            all.iter()
                .map(|b| (a == b, discriminant(a) == discriminant(b)))
                .collect::<Vec<_>>()
        );
    }
    const NEXT: u128 = Wide::C as u128 + 1;
    println!("{NEXT} {}", Only::X as u128);
    println!(
        "{:?}",
        [Chain::First, Chain::Second, Chain::Third].map(|c| (c, c as u8))
    );
}

trait Makes {
    type Made;
    fn make(self) -> Self::Made;
}
struct Seven;
impl Makes for Seven {
    type Made = std::ops::Range<u8>;
    fn make(self) -> Self::Made {
        0..7
    }
}
fn copied() -> impl Iterator<Item: Copy + Debug + Sum<u64>> {
    [1u64, 2].into_iter()
}
fn made() -> impl Makes<Made: Clone + Iterator<Item: Add<u8, Output: Into<u32>>>> {
    Seven
}

struct Table;
fn left() -> &'static str {
    "left"
}
impl<F: Fn() -> &'static str> Index<F> for Table {
    type Output = str;
    fn index(&self, f: F) -> &str {
        f()
    }
}
fn early(x: u8) -> &'static str {
    match return {
        match x {
            0 => "none",
            _ => "some",
        }
    } {}
}
const OVER: (Option<i128>, i128) = (i128::MIN.checked_mul(-1), i128::MIN.wrapping_mul(-1));

fn main() {
    wide();
    let x = copied().next().unwrap();
    println!("{x:?} {x:?}");
    let all = made().make();
    println!(
        "{}",
        all.clone().chain(all).map(|x| (x + 1).into()).sum::<u32>()
    );
    println!("{} {}", &Table[left], &Table[|| "right"]);
    println!("{} {}", early(0), early(1));
    println!("{OVER:?}");
    println!(
        "{}",
        TypeId::of::<dyn Send + Sync>() == TypeId::of::<dyn Sync + Send>()
    );
    for _ in 0..2 {
        unsafe { std::mem::zeroed() }
    }
}
