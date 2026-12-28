//! Macros and modules with raw names.

struct V {
    a: [f32; 2],
    b: [u16; 2],
}
impl V {
    fn z() -> V {
        V {
            a: [0.; 2],
            b: [0; 2],
        }
    }
}
mod m {
    #[macro_export]
    macro_rules! offset_of {
        ($i:expr, $T:path, $f:tt) => {{
            let $T { $f: _, .. };
            let r: &$T = &$i;
            let a = r as *const _ as usize;
            (&r.$f as *const _ as usize) - a
        }};
    }
}
mod k {
    pub use crate::*;
}
use k::*;
fn main() {
    println!("{}", offset_of!(V::z(), V, b));
    gen_it();
    let c = tst::r#offset_of::t();
    println!("{c}");
}
fn gen_it() {
    let x = 5u32;
    println!("{}", x | 1);
}
mod tst {
    pub mod offset_of {
        pub fn t() -> u8 {
            3
        }
    }
}
