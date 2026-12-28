//! A closure behind `impl Display`.

use std::fmt::{self, Display, Formatter};
struct FormatFn<F: (Fn(&mut Formatter) -> fmt::Result)>(F);
impl<F: Fn(&mut Formatter) -> fmt::Result> Display for FormatFn<F> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        (self.0)(f)
    }
}
enum V {
    A,
    B,
}
fn v(v: V) -> impl fmt::Display {
    FormatFn(move |f| match v {
        V::A => f.write_str("a "),
        V::B => Ok(()),
    })
}
fn main() {
    println!("[{}] [{}]", v(V::A), v(V::B));
}
