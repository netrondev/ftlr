//! The names of types that are declared in functions and methods.
use std::any::type_name;
mod m {
    pub struct A;
    impl A {
        pub fn f() -> &'static str {
            struct L;
            std::any::type_name::<L>()
        }
        pub fn g<T>() -> &'static str {
            struct L;
            std::any::type_name::<(L, T)>()
        }
    }
}
trait T {
    fn h() -> &'static str;
}
impl T for m::A {
    fn h() -> &'static str {
        enum E {}
        type_name::<E>()
    }
}
struct G<X>(X);
impl<X> G<X> {
    fn k() -> &'static str {
        struct Q;
        type_name::<Q>()
    }
}
impl<X: Clone> T for G<X> {
    fn h() -> &'static str {
        struct Q;
        type_name::<Q>()
    }
}
fn a() -> &'static str {
    struct V;
    type_name::<V>()
}
fn b() -> &'static str {
    struct V;
    {
        struct V;
        type_name::<V>()
    }
}
fn c() -> &'static str {
    fn d() -> &'static str {
        struct V<T>(T);
        type_name::<V<u8>>()
    }
    d()
}
fn main() {
    println!("{} {}", m::A::f(), m::A::g::<u8>());
    println!("{}", m::A::h());
    println!("{} {}", G::<u8>::k(), G::<u8>::h());
    println!("{} {} {}", a(), b(), c());
    println!(
        "{} {}",
        type_name::<dyn Fn(i32, i32) -> i32>(),
        type_name::<dyn FnMut(u8) + Send>()
    );
    println!(
        "{} {}",
        type_name::<Box<dyn FnOnce() -> Vec<u8>>>(),
        type_name::<dyn Iterator<Item = u8>>()
    );
    println!("{}", {
        struct M;
        type_name::<M>()
    });
    const N: &str = {
        struct M;
        let _ = M;
        "n"
    };
    println!("{N}");
    fn n<T>(_: T) -> &'static str {
        type_name::<T>()
    }
    println!("{} {}", n(a), n(<m::A as T>::h));
    struct P(u8);
    println!("{}", n(P) != n(P(1)));
}
