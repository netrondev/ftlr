//! Names keep the place that they come from when a procedural macro gives them back: a local of a
//! `macro_rules` macro is not the one of its caller, and is found by what the macro calls.
use of_macros::{groups, just, put, same};

macro_rules! sum {
    (@next $first:ident, $($rest:ident,)* | $states:expr, $k:tt, $($more:tt,)*) => {{
        let own = if $states[$k] > 1 { $states[$k] * 10 } else { 0 };
        let n = own + $first;
        n + sum!(@next $($rest,)* | $states, $($more,)*)
    }};
    (@next | $states:expr, $($more:tt,)*) => { $states.len() as i32 };
    ($($all:ident,)+ | $states:expr) => { sum!(@next $($all,)+ | $states, 0, 1, 2, 3,) };
}

macro_rules! make {
    ($name:ident $value:ident $($field:ident)+) => {
        #[same]
        fn $name($($field: i32),+) -> i32 {
            let states = [1, 2, 3];
            let $value = 100;
            let add = |a: i32| { a | states[0] };
            let n = 1;
            sum!($($field,)+ | states) + add($value) + n
        }
    };
}
make! { one n a }
make! { two states a b }
make! { three add a b c }

macro_rules! with_argument {
    ($name:ident, $x:ident) => {
        #[put({ let y = 5; $x + y + hidden })]
        fn $name($x: i32) -> i32 {
            let y = 7;
            let hidden = { 1000 };
            here!() + y
        }
    };
}
with_argument!(argument, y2);
with_argument!(other, hidden2);

macro_rules! in_place {
    ($x:ident) => {{
        let t = 3;
        just!({
            let u = |k: i32| k * t;
            { u($x) + t }
        })
    }};
}

// What an expression or a type stands for stays together, also in what a procedural macro gets.
macro_rules! together {
    ($e:expr, $t:ty, $x:tt, $i:ident, $l:lifetime, $b:block, $p:pat, $v:vis) => {{
        println!("{}", groups!($e * 2, $t, $x, $i, $l, $b, $p, $v fn));
        println!("{}", just!($e * 2));
    }};
}
macro_rules! again {
    ($e:expr) => {
        together!($e, u8, [1 2], a, 'a, { 3 }, Some(_), pub)
    };
}

fn main() {
    println!("{} {} {}", one(1), two(1, 2), three(1, 2, 3));
    println!("{} {}", argument(1), other(2));
    let t = 11;
    println!("{}", in_place!(t));
    together!(1 + 2, Vec<u8>, (1 2), b, 'b, { 3; 4 }, 1 | 2, pub(crate));
    again!(3 - 1);
}
