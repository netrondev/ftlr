//! Two modules have a macro of the same name, and others use them before they are read.
mod write {
    pub mod user {
        use super::parts::macros::each;
        macro_rules! names {
            ($a:ident < T $(, $p:ident : $b:ident)* >) => {
                #[allow(non_snake_case)]
                pub fn $a() -> &'static str {
                    stringify!($a $($p $b)*)
                }
            };
        }
        each!(names);
    }
    mod parts {
        pub(crate) mod macros {
            macro_rules! each {
                ($m:ident, $T:tt) => {
                    $m!(Tree<$T>);
                    $m!(Hash<$T, H: Sized>);
                };
                ($m:ident) => {
                    each!($m, T);
                };
            }
            pub(crate) use each;
        }
    }
}
mod read {
    pub mod user {
        use super::parts::macros::each;
        macro_rules! names {
            ($a:ident < T $(: $b:ident $(+ $c:ident)*)? >, $e:expr) => {
                #[allow(non_snake_case)]
                pub fn $a() -> String {
                    format!("{} {}", stringify!($a $($b $($c)*)?), $e)
                }
            };
        }
        each!(names);
    }
    mod parts {
        pub(crate) mod macros {
            macro_rules! each {
                ($m:ident) => {
                    $m!(Tree<T: Ord>, 1 + 1);
                    $m!(Hash<T: Eq + Hash>, "two");
                };
            }
            pub(crate) use each;
        }
    }
}
fn main() {
    println!("{}, {}", write::user::Tree(), write::user::Hash());
    println!("{}, {}", read::user::Tree(), read::user::Hash());
}
