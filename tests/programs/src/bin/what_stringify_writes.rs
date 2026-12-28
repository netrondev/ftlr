//! The text of `stringify!`, which programs read: spaces as in the source, or as rustc puts them around
//! what a macro wrote, and lines of 78.
#![allow(unused_macros, clippy::all)]

macro_rules! ops {
    ($m:ident) => {
        $m! {
            /// Documentation.
            add = Add { x: Vec<i32>, y: Option<Vec<u8>>, z: &'static str, w: [u8; 4], t: (i32, u8), f: fn(u8) -> u8, u: Box<dyn Fn(&str) -> bool + 'static> };
            nothing = Nothing {};
        }
    };
}
macro_rules! show {
    ($($(#[$m:meta])* $n:ident = $N:ident { $($f:ident : $t:ty),* };)*) => {
        [$((stringify!($n), stringify!($N), vec![$(stringify!($m)),*], vec![$((stringify!($f), stringify!($t))),*])),*]
    };
}
macro_rules! written {
    () => {
        [
            stringify!(a.b(c) == !d && x::<u8>()),
            stringify!(let (a, b) = y![1, 2];),
            stringify!(#[derive(Debug)] pub(crate) struct S<'a, T: Copy = u8>(pub &'a [T]);),
            stringify!(match x { 1 | 2 => {}, 3..=4 if !y => { z += -1 } _ => return }),
            stringify!(for i in 0..n { print!("{i}"); a[i] <<= 2; b >>= 1; c = *d % e ^ f }),
            stringify!($crate::x::y),
            stringify!(r#type r#for 'a 1.5e3 0x1F_u8 b"x" c"y" r#"z"# '\n' b'c'),
            stringify!(if let Some(ref mut x) = self.next()? && x.len() > 3 { x.0 .1 } else { &&y }),
        ]
    };
}
macro_rules! expr {
    ($e:expr) => {
        stringify!($e)
    };
}
macro_rules! parts {
    ($p:path, $t:ty, $v:vis, $b:block, $l:lifetime, $i:item, $x:pat, $s:stmt) => {
        [stringify!($p = $t), stringify!($v struct), stringify!($b;), stringify!(&$l T), stringify!($i), stringify!($x => $s)]
    };
}

fn main() {
    for (n, name, docs, fields) in ops!(show) as [(&str, &str, Vec<&str>, Vec<(&str, &str)>); 2] {
        println!("{n} {name} {docs:?} {fields:?}");
    }
    for s in written!() {
        println!("{s}");
    }
    println!("{}", expr!(a + b.c::<D>(1, -2) * !f(&x)));
    println!("{}", expr!(a + b));
    println!(
        "{}",
        stringify!(
            a+b   *  c /* comment */ - d // more
        .e ( f , g ) [ 0 ]
        )
    );
    println!("{}", stringify!({ x } {y} { } ( z ) [ w ]));
    for s in parts!(std::vec::Vec::<u8>, &'static [u8], pub(super), { let a=1; a }, 'long, fn f(a:u8)->u8 { a+1 }, Some(1..=3) | None, let x=2)
    {
        println!("{s}");
    }
    // Longer than a line.
    println!(
        "{}",
        stringify!(
            this_is_a_long_name(with, some, arguments).and_a_method(with, more, of, them)
                + another_long_name * and_so_on
        )
    );
    println!(
        "{}",
        stringify!(
            fn long(argument: Type, other: Type) -> Result {
                let value = compute(argument, other)?;
                if value.is_good() {
                    return Ok(value);
                }
                Err(Problem::new("a long text that goes on and on", value))
            }
        )
    );
    println!(
        "{}",
        expr!(
            first
                .iter()
                .zip(second.iter())
                .filter(|(a, b)| a != b)
                .map(|(a, b)| (a.clone(), b.clone()))
                .collect::<Vec<(String, String)>>()
        )
    );
}
