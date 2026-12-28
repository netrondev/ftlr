//! Macros of a crate with an old edition follow the rules of that edition, also in a newer crate.
#![allow(clippy::all)]

use of_2018::{
    Counter, Generator, Loud, arrays, closure, either, event, last, sum, values_of_panics, whole,
};

fn text(n: i32) -> String {
    format!("text {n}")
}
fn last_here() -> usize {
    let x = Loud("local");
    Loud("made at the end").text().len() + x.text().len()
}

mod with_its_own {
    #[allow(unused_macros)]
    macro_rules! inner_of_2018 {
        ($x:expr) => {
            compile_error!("not this one")
        };
    }
    pub fn all() -> (i32, i32) {
        (of_2018::outer_of_2018!(1), of_2018::inner_of_2018!(1))
    }
}

fn main() {
    println!("{:?}", with_its_own::all());
    println!("{:#?}", values_of_panics());
    let mut c = Counter { r#gen: 3 };
    println!("{} {}", c.r#gen::<u64>(), c.r#gen);
    event!("{} and {}", text(1), Loud("in a macro").text());
    either!(Loud(""));
    if let Some(n) = Loud("").length() {
        println!("some {n}")
    } else {
        println!("none")
    }
    println!("{} {}", last(), last_here());
    whole();
    let pair = (Loud("a"), Loud("b"));
    {
        let f = closure!(pair);
        f();
        println!("{}", std::mem::size_of_val(&f));
    }
    println!("after the closure");
    let pair = (Loud("c"), Loud("d"));
    {
        let f = move || println!("inside {}", pair.0.text());
        f();
        println!("{}", std::mem::size_of_val(&f));
    }
    println!("after the closure");
    println!("{} {}", arrays(), sum!([4, 5]));
    println!("{}", [4, 5].into_iter().map(|x: i32| x).sum::<i32>());
    let ignored = Loud("not captured");
    {
        let f = move || {
            let _ = ignored;
        };
        f();
        println!("{}", std::mem::size_of_val(&f));
    }
    println!("end");
}
