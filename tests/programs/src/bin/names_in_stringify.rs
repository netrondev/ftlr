//! Names from `$x:ident` in the text of `stringify!`.
macro_rules! m { ($i:ident, $t:tt) => { println!("{}", stringify!($i.$i() $i!() $i () x() $t() $t!() fn $i(a: $i) $i[1] $i{1})); }; }
macro_rules! n { ($($t:tt)*) => { m!($($t)*); println!("{}", stringify!($($t)* ())); }; }
fn main() {
    m!(name, other);
    m!(r#type, r#fn);
    n!(abc, x);
    println!("{}", stringify!(a.b () c() d!()));
}
