//! Conditions and numbers that macros get as expressions, and other rare forms.

use std::ops::{Add, Neg, Not, RangeTo};
macro_rules! chosen {
    ($e:expr, $n:ident) => {
        #[cfg($e)]
        fn $n() -> &'static str {
            "yes"
        }
        #[cfg(not($e))]
        fn $n() -> &'static str {
            "no"
        }
    };
}
chosen!(true, a);
chosen!(any(false, all(unix, target_pointer_width = "64")), b);
chosen!(target_pointer_width = "16", c);
macro_rules! selected {
    ($e:expr, $n:ident) => {
        cfg_select! {
            $e => {
                fn $n() -> u8 {
                    1
                }
            }
            _ => {
                fn $n() -> u8 {
                    2
                }
            }
        }
    };
}
selected!(any(unix, windows), d);
selected!(not(unix), e);
macro_rules! unit {
    () => {{ () }};
}
#[derive(Clone, Copy)]
struct X;
impl std::ops::BitOr<X> for () {
    type Output = ();
    fn bitor(self, _: X) {
        println!("or");
    }
}
struct Foo(usize);
impl Add<RangeTo<usize>> for Foo {
    type Output = usize;
    fn add(self, r: RangeTo<usize>) -> usize {
        self.0 + r.end
    }
}
struct Unsized<T: ?Sized> {
    a: i32,
    inner: T,
}
trait Get {
    fn get(&self) -> i32;
}
impl Get for i32 {
    fn get(&self) -> i32 {
        *self
    }
}
macro_rules! ranges { ($($e:expr),*) => { [$(stringify!($e)),*] } }
const REM: f64 = -7.5 % 2.0;
fn main() {
    println!("{} {} {} {} {}", a(), b(), c(), d(), e());
    println!(
        "{}",
        concat!(
            1, 0x10_u8, 1_000, -5, 4f32, 4.50, 1e3, 'a', '\n', true, "\t{}"
        )
    );
    match X {
        X if std::hint::black_box(false) => {}
        X if std::hint::black_box(true) => unit! {} | X,
        X => {}
    }
    println!("{} {:?} {REM}", Foo(3) + ..4, ranges!(!..0, -..0, *..0));
    let mut n = 0;
    match (1, 2) {
        (_ | _, _)
            if {
                n += 1;
                n == 2
            } =>
        {
            println!("second {n}")
        }
        _ => println!("none {n}"),
    }
    let foo: &Unsized<dyn Get> = &Unsized { a: 32, inner: 32 };
    println!("{} {}", foo.a, foo.inner.get());
    let _ = (Neg::neg(1), Not::not(true));
    println!("{}", 4 + 7 * 2);
}
