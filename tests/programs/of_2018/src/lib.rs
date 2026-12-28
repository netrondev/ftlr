//! Macros and functions of a crate with an old edition, for `editions.rs`.
pub mod orders;

use std::fmt::Debug;

pub struct Loud(pub &'static str);
impl Loud {
    pub fn text(&self) -> &str {
        self.0
    }
    pub fn length(&self) -> Option<usize> {
        if self.0.is_empty() {
            None
        } else {
            Some(self.0.len())
        }
    }
}
impl Drop for Loud {
    fn drop(&mut self) {
        println!("drop {:?}", self.0);
    }
}
/// `gen` is a keyword since the edition of 2024.
pub trait Generator {
    fn next(&mut self) -> u32;
    fn gen<T: From<u32>>(&mut self) -> T {
        self.next().into()
    }
}
pub struct Counter {
    pub gen: u32,
}
impl Generator for Counter {
    fn next(&mut self) -> u32 {
        self.gen += 1;
        self.gen
    }
}
pub fn show(all: &[Option<&dyn Debug>]) {
    println!("{:?}", all);
}

/// As the macros of `tracing`: what is made at the end of the inner block lives as long as the call.
#[macro_export]
macro_rules! event {
    ($($t:tt)*) => {
        (|all: &[Option<&dyn std::fmt::Debug>]| $crate::show(all))({
            &[Some(&format_args!($($t)*) as &dyn std::fmt::Debug)]
        })
    };
}
/// What the condition makes is gone after `else`.
#[macro_export]
macro_rules! either {
    ($x:expr) => {
        if let Some(n) = $x.length() {
            println!("some {}", n)
        } else {
            println!("none")
        }
    };
}
#[macro_export]
macro_rules! sum {
    ($x:expr) => {
        $x.into_iter().map(|x: &i32| *x).sum::<i32>()
    };
}
#[macro_export]
macro_rules! closure {
    ($x:ident) => {
        move || println!("inside {}", $x.0.text())
    };
}

pub fn last() -> usize {
    let x = Loud("local");
    Loud("made at the end").text().len() + x.text().len()
}
pub fn whole() {
    let pair = (Loud("first"), Loud("second"));
    {
        let f = move || pair.0.text().len();
        println!("{} in a closure of {}", f(), std::mem::size_of_val(&f));
    }
    println!("after the closure");
}
pub fn arrays() -> i32 {
    let l = [1, 2, 3];
    let from_array: i32 = l.into_iter().map(|x: &i32| *x).sum();
    let from_box: i32 = l
        .to_vec()
        .into_boxed_slice()
        .into_iter()
        .map(|x: &i32| *x)
        .sum();
    from_array + from_box
}

/// Calls another macro of this crate without `$crate`, whatever has its name elsewhere.
#[macro_export(local_inner_macros)]
macro_rules! outer_of_2018 {
    ($x:expr) => {
        inner_of_2018!($x + 1)
    };
}
#[macro_export]
macro_rules! inner_of_2018 {
    ($x:expr) => {
        $x * 10
    };
}

/// What `panic!` with one argument leaves here: it is no format string, and can be any value.
pub fn values_of_panics() -> Vec<String> {
    let text = |f: fn()| {
        let e = std::panic::catch_unwind(f).unwrap_err();
        let number = e.downcast_ref::<i32>().map(|n| format!("number {n}"));
        let owned = e.downcast_ref::<String>().map(|n| format!("owned {n}"));
        number
            .or(owned)
            .or(e.downcast_ref::<&str>().map(|n| format!("text {n}")))
            .unwrap_or_default()
    };
    vec![
        text(|| panic!("{name}")),
        text(|| panic!(5)),
        text(|| panic!(String::from("given"))),
        text(|| panic!("{} {}", std::hint::black_box(1), 2)),
        text(|| assert!(1 > 2, "{} {name}")),
        text(|| assert!(1 > 2, 7)),
        text(|| unreachable!("{name}")),
    ]
}
