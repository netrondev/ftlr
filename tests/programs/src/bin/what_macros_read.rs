//! The text that procedural macros get from tokens.

use of_macros::{text, text_again, text_of_text, texts};

macro_rules! all {
    ($($t:tt)*) => {
        println!("{}\n{}\n{}", text!($($t)*), text_again!($($t)*), texts!($($t)*));
    };
}
macro_rules! through {
    ($e:expr, $t:ty, $i:ident, $l:lifetime) => {
        println!("{}\n{}", text!($e * 2, [$t], $i.$i, &$l u8), text_again!($e * 2, [$t], $i.$i, &$l u8));
    };
}

#[rustfmt::skip]
fn main() {
    println!("{}", text!(Debug, Clone));
    println!("{}", text_again!(Debug, Clone));
    all!(fn f<'a, T: Copy+'a>(x: &'a [T; 3], y:Vec<Vec<u8>>) -> Option<(T,)> where T:Sized { x.0[1]; !y && -1 != 2 });
    all!(#[doc = "text"] pub(crate) struct A { b: u8, c: [u8;4] } impl A {} mod m{} );
    all!(a+b, a + b, a ..= b, x..=y, ..z, a|b, a || b, |x|x+1, a<<=2, m!{a}, m! [b], $x, $ y, 'a: loop{break 'a}, 'x', b'y', 1.0f32, 1..2, r#type, r"raw", _x, _);
    all!(if !x { return; } else if(y) {} match(z) { Some(_) => (), _ => {} } Self(1) Self {} self . x . y crate::a::B super :: c dyn Fn(u8)->u8 async move { x.await } );
    all!(let(a, b)=(1, 2); a.0.1; x as u8; &mut y; &&z; *p; **q; a=>b; a->b; a::<b>; a?; a ?; #![x]);
    all!(struct Long { first_field: HashMap<String, Vec<Option<u32>>>, second_field: HashMap<String, Vec<Option<u32>>>, third: [u8; 32] } fn after(argument_one: usize, argument_two: usize, argument_three: usize) -> usize { argument_one + argument_two * argument_three });
    through!(1 + x, Vec<u8>, name, 'life);
    println!("{}", text_of_text!("a.b(c , d)  [1,2 ]{e:f }g"));
}
