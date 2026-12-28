//! Assertions in constants, from macros in macros.

macro_rules! ca {
    ($x:expr $(,)?) => {
        #[allow(unknown_lints, eq_op)]
        const _: [(); 0 - !{
            const ASSERT: bool = $x;
            ASSERT
        } as usize] = [];
    };
}
macro_rules! ce {
    ($x:expr, $y:expr $(,)?) => {
        ca!($x == $y);
    };
}
trait Q {
    const K: ();
}
impl Q for u8 {
    const K: () = {
        ce!(align_of::<u8>(), 1);
    };
}
fn main() {
    ce!(1, 1);
    ca!(true);
    println!("{:?}", <u8 as Q>::K);
}
