//! What macros give to other macros: paths, text for attributes, and parts that are nothing.

mod escaped_braces {
    use std::fmt::Write;
    pub fn main() {
        let v = 0x1f600u32;
        let mut s = String::new();
        write!(s, "\\u{{{v:04X}}}").unwrap();
        println!("{s}");
        println!("{{{v:>8}}} {{{}}} {v:02X}{{}}", 5);
    }
}
mod chosen_blocks {
    macro_rules! choose {
        (true $then:tt $($else:tt)*) => {
            $then
        };
        (false $then:tt $else:tt) => {
            $else
        };
    }
    macro_rules! shared { (is = $f:ident, item = $I:ty, fwd = $S:ty, $(rev = $R:path,)? next($self:ident) $n:block, $(back $b:block,)? fields = $fields:tt,) => {
    pub const fn copy(&self) -> Self { let Self $fields = *self; Self $fields }
    $( pub const fn rev(self) -> choose!($f $R $S) { let Self $fields = self; type Type<T> = T; Type::<choose!($f $R $S)> $fields } )?
    pub const fn next(mut $self) -> Option<($I, Self)> { choose!{ $f $n $($b)? } }
    $( pub const fn back(mut $self) -> Option<($I, Self)> { choose!{ $f $b $n } } )?
} }
    macro_rules! imp { ($($Int:ty),*) => { $(
    impl Up<$Int> { shared!{ is = true, item = $Int, fwd = Up<$Int>, rev = Down<$Int>, next(self) { if self.a < self.b { let r = self.a; self.a += 1; Some((r, self)) } else { None } }, back { if self.a < self.b { self.b -= 1; Some((self.b, self)) } else { None } }, fields = { a, b }, } }
    impl Down<$Int> { shared!{ is = false, item = $Int, fwd = Up<$Int>, rev = Down<$Int>, next(self) { if self.a < self.b { let r = self.a; self.a += 1; Some((r, self)) } else { None } }, back { if self.a < self.b { self.b -= 1; Some((self.b, self)) } else { None } }, fields = { a, b }, } }
)* } }
    #[derive(Clone, Copy)]
    pub struct Up<T> {
        a: T,
        b: T,
    }
    #[derive(Clone, Copy)]
    pub struct Down<T> {
        a: T,
        b: T,
    }
    imp! {usize}
    pub fn main() {
        let u = Up { a: 1usize, b: 4 };
        let (x, u) = u.next().unwrap();
        let (y, d) = u.rev().next().unwrap();
        println!("{x} {y} {} {}", d.a, d.rev().copy().next().unwrap().0);
    }
}
mod names_for_c {
    macro_rules! name {
        ($n:expr) => {
            stringify!($n)
        };
    }
    macro_rules! pre {
        ($n:expr) => {
            concat!("str", stringify!($n))
        };
    }
    unsafe extern "C" {
        #[link_name = name!(strlen)]
        fn length(s: *const u8) -> usize;
        #[link_name = pre!(cmp)]
        fn compare(a: *const u8, b: *const u8) -> i32;
        #[link_name = concat!("a", "bs")]
        fn absolute(a: i32) -> i32;
    }
    #[doc = concat!("a ", "b")]
    #[doc = name!(x)]
    pub fn main() {
        unsafe {
            println!(
                "{} {} {}",
                length(b"abc\0".as_ptr()),
                compare(b"a\0".as_ptr(), b"a\0".as_ptr()),
                absolute(-4)
            );
        }
    }
}
mod nothing_between_separators {
    macro_rules! tuples { ($($($t:ident),*);*) => { $( impl<$($t: Go),*> Go for ($($t,)*) { fn go() -> usize { 1 $(+ $t::go())* } } )* }; }
    macro_rules! count { ($($($t:ident)*;)*) => { [$( [$(stringify!($t)),*].len() + 0 ),*] }; }
    macro_rules! parts { ($($($t:ident)*),* ; $e:expr) => { ($e, [$( { let v: Vec<&str> = vec![$(stringify!($t)),*]; v.len() } ),*]) }; }
    trait Go {
        fn go() -> usize;
    }
    impl Go for u8 {
        fn go() -> usize {
            1
        }
    }
    tuples! { A; A, B; A, B, C; }
    struct Wrap<T>(T);
    impl<T: std::fmt::Debug> Wrap<T> {
        fn make(x: T) -> String {
            format!("{x:?}")
        }
    }
    macro_rules! with {
        ($e:expr, $p:path) => {
            $p($e)
        };
    }
    macro_rules! field {
        ($t:path, $f:tt) => {
            |x: $t| {
                let $t { $f: y, .. } = x;
                y
            }
        };
    }
    struct Pair<T> {
        a: T,
        b: u8,
    }
    pub fn main() {
        println!("{} {}", <()>::go(), <(u8, u8, u8)>::go());
        println!("{:?} {:?}", count!(a b; c;), parts!(a b, , c; 5));
        println!("{}", with!(5, Wrap<i32>::make));
        let p = field!(Pair<i32>, a)(Pair { a: -1, b: 2 })
            + field!(Pair<i32>, b)(Pair { a: -1, b: 2 }) as i32;
        println!("{p}");
        let params = 3;
        println!(
            "a {\
        {{params}}} {params}"
        );
    }
}
mod documented_patterns {
    macro_rules! two {
        (
            first = $a:expr,
            /// Not a part of the pattern.
            second = $b:expr,
        ) => {
            $a - $b
        };
    }
    pub fn main() {
        println!(
            "{}",
            two! {
                first = 5,
                second = 3,
            }
        );
    }
}

/// `$do;` where the argument is a call of a macro that makes statements.
mod calls_as_statements {
    macro_rules! set {
        ($x:ident, $v:expr) => {
            $x = $v;
            $x += 1;
        };
    }
    macro_rules! twice {
        ($do:expr) => {
            $do;
            $do;
        };
    }
    pub fn main() {
        let mut x = 0;
        twice!(set!(x, x * 10 + 5));
        println!("{x}");
    }
}
/// A macro by its path, and a function that has the name of one.
mod paths_of_macros {
    mod texts {
        pub fn format(x: u32) -> String {
            format!("<{x}>")
        }
        macro_rules! shout {
            ($x:expr) => {
                format!("{}!", $x)
            };
        }
        pub(super) use shout;
        pub mod inner {
            use super::format;
            pub fn run() {
                println!("{} {:03} {}", format(1), 7, format!("{:?}", "a"));
                println!("{} {}", super::shout!("inner"), self::own!());
            }
            macro_rules! own {
                () => {
                    "own"
                };
            }
            use own;
        }
    }
    pub fn main() {
        texts::inner::run();
        println!("{}", texts::shout!(5));
    }
}
/// What calls a macro before its definition is over uses the one that was there.
mod scopes {
    macro_rules! which {
        () => {
            1
        };
    }
    fn first() -> i32 {
        which!()
    }
    macro_rules! which {
        () => {
            2
        };
    }
    fn second() -> i32 {
        which!()
    }
    pub fn main() {
        println!("{} {}", first(), second());
    }
}

fn main() {
    documented_patterns::main();
    escaped_braces::main();
    chosen_blocks::main();
    names_for_c::main();
    nothing_between_separators::main();
    calls_as_statements::main();
    paths_of_macros::main();
    scopes::main();
}
