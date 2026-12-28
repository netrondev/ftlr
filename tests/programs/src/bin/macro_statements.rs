//! Macros that take statements, and constants in constants.

use std::fmt::{self, Write};
const MARK: &str = "M";
macro_rules! tap { ( $s:ident, mut $i:ident => { $($stmt:stmt)* } ) => { { let mut $i = $s; $($stmt)*; $i } }; }
macro_rules! check {
    ($e:expr) => {
        if !$e {
            panic!("no")
        }
    };
}
macro_rules! casts {
    ($x:expr) => {
        const _: [(); 0 - !{
            const A: bool = $x;
            A
        } as usize] = [];
    };
}
casts!(2 + 2 == 4);
casts!(core::mem::size_of::<u32>() == 4 && true);
struct V(Vec<i32>);
impl V {
    fn add(self) -> Self {
        tap!(self, mut this => { this.0.push(1); })
    }
    fn two(self) -> Self {
        tap!(self, mut this => { check!(this.0.len() == 1); })
    }
    fn three(self) -> Self {
        tap!(self, mut this => { let n = 3; this.0.push(n); if n > 2 { this.0.push(9) } })
    }
}
struct D(u8);
impl fmt::Display for D {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            0 => write!(
                f,
                "holds no {MARK}, and no single \
                 marks"
            ),
            1 => write!(f, "holds no {MARK} record"),
            _ => write!(f, "{n} {:?}", self.0, n = 4),
        }
    }
}
fn main() {
    println!("{:?}", V(vec![]).add().two().three().0);
    let mut s = String::new();
    for k in 0..3 {
        write!(s, "{}|", D(k)).unwrap();
    }
    println!("{s}");
}
