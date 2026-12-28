//! Literals become part of the text of `format_args!`.

use std::panic::catch_unwind as cu;
use std::fmt::{Display, Formatter, Result as R};
struct Raw<'a>(std::fmt::Arguments<'a>);
impl Display for Raw<'_> { fn fmt(&self, f: &mut Formatter) -> R { write!(f, "{:?} {}", self.0.as_str(), self.0) } }
macro_rules! p { ($($t:tt)*) => { println!("{}", Raw(format_args!($($t)*))) }; }
fn main() {
    std::panic::set_hook(Box::new(|i| println!("hook {:?} {:?}", i.payload().downcast_ref::<&str>(), i.payload().downcast_ref::<String>())));
    let x = 5;
    let _ = cu(|| panic!("die {}", 1));
    let _ = cu(|| panic!("die {x}"));
    let _ = cu(|| panic!("die {}", "now"));
    let _ = cu(|| assert!(false, "{} {{}} {a}", "a{b}", a = 0x1f_u8));
    let _ = cu(|| unreachable!("{}", 1usize));
    p!("a{}", "b");
    p!("a{}{}{}", "b", x, 3i64);
    p!("{1} {0} {}", "z", 4);
    p!("{:>5}|{}|{:?}", "z", 4, "q");
    p!("{0:>1$}|{}", "z", 4);
    p!("{:.*}|{}", 2, 1.5, "n");
    p!("{} {} {}", 1.5, 1e3, 2f32);
    p!("{} {} {}", &"r", ("s"), &(7));
    p!("{} {}", concat!("a", 1), stringify!(u v));
    p!("{} {} {}", 'c', true, -1);
    p!("{} {} {}", 0b11, 0o17u16, 1_000isize);
    p!("{n} {n:?} {m}", n = "n", m = x);
    p!("no");
    println!("{} {}", 18446744073709551615u64, 340282366920938463463374607431768211455u128);
}
