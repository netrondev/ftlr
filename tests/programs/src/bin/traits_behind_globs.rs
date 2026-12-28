//! An import or item with the name of a trait hides the one that `use other::*` would bring.
#![allow(unused_imports, dead_code)]
mod css {
    pub trait ToCss {
        fn go(&self) -> u32 {
            1
        }
    }
    pub trait Other {
        fn other(&self) -> u32 {
            2
        }
    }
    pub trait Third {
        fn third(&self) -> u32 {
            3
        }
    }
    impl ToCss for u8 {}
    impl Other for u8 {}
    impl Third for u8 {}
    pub struct P;
}
mod mine {
    pub trait ToCss {
        fn go(&self) -> &'static str {
            "mine"
        }
    }
    impl ToCss for u8 {}
    pub mod all {
        pub use super::super::css::*;
        pub use super::ToCss;
    }
}
mod a {
    use super::css::*;
    use super::mine::ToCss;
    pub fn f() {
        println!("{} {} {}", 5u8.go(), 5u8.other(), 5u8.third());
        let _ = P;
    }
}
mod b {
    use super::mine::all::*;
    pub fn f() {
        println!("{} {}", 5u8.go(), 5u8.other());
    }
}
mod c {
    use super::css::*;
    pub trait Other {
        fn another(&self) {}
    }
    pub fn f() {
        println!("{} {}", 5u8.go(), 5u8.third());
    }
}
mod d {
    use super::css::*;
    pub fn f() {
        #[allow(unused_imports)]
        use super::mine::ToCss as _;
        println!("{}", 5u8.other());
    }
}
mod e {
    pub use super::css::ToCss as Renamed;
    pub mod g {
        use super::*;
        pub trait ToCss {}
        pub fn f() {
            println!("{}", 5u8.go());
        }
    }
}
fn main() {
    a::f();
    b::f();
    c::f();
    d::f();
    e::g::f();
}
