//! Labels that macros write, also as the very first thing, and those that they are given.

macro_rules! br {
    ($a:lifetime) => {
        break $a;
    };
}
macro_rules! br2 {
    ($b:lifetime) => {
        'b: loop {
            break $b;
        }
    };
}
macro_rules! br3 {
    ($b:lifetime) => {
        'b: loop {
            println!("in");
            if true {
                break 'b;
            }
            break $b;
        }
    };
}
macro_rules! co { ($b:lifetime, $n:ident) => { 'b: for _ in 0..2 { $n += 1; if $n < 3 { continue $b; } break 'b; } } }
macro_rules! bl { ($b:lifetime) => { 'b: { if true { break $b 3; } break 'b; } } }
fn given() {
    'c: loop {
        br!('c);
    }
    println!("1");
    'b: loop {
        println!("o");
        br2!('b);
    }
    println!("2");
    let mut k = 0;
    'b: loop {
        k += 1;
        if k > 2 {
            break;
        }
        br3!('b);
    }
    println!("3 {k}");
    let mut n = 0;
    let mut m = 0;
    'b: while m < 5 {
        m += 1;
        co!('b, n);
        break;
    }
    println!("{n} {m}");
    let v = 'b: {
        bl!('b);
        4
    };
    println!("{v}");
}

macro_rules! a {
    () => {
        'b: loop {
            break 'b;
        }
    };
}
macro_rules! b {
    ($x:expr) => {
        'b: loop {
            $x;
            break 'b;
        }
    };
}
macro_rules! c {
    () => {
        'b: loop {
            loop {
                break 'b;
            }
        }
    };
}
macro_rules! d {
    () => {
        'b: while true {
            break 'b;
        }
    };
}
macro_rules! e {
    () => {{
        'b: loop {
            break 'b;
        }
    }};
}
fn main() {
    given();
    println!("0");
    d!();
    println!("d");
    {
        e!();
    }
    println!("e");
    let () = a!();
    println!("a");
    b!(1);
    println!("b");
    c!();
    println!("c");
}
