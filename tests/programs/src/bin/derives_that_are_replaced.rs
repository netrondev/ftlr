//! A `use` can give another meaning to `derive`.

mod usual {
    #[derive(Debug, Clone, Default)]
    pub struct A(pub u8);
}
mod replaced {
    use of_macros::derive;

    #[derive(Debug, Clone)]
    pub struct B(pub u8);
    #[::core::prelude::v1::derive(Debug)]
    pub struct C(pub u8);
}
#[of_macros::derive(Debug, PartialEq)]
struct D(u8);

fn main() {
    println!(
        "{:?} {:?} {}",
        usual::A::default(),
        replaced::B(1).clone(),
        replaced::B::DERIVED
    );
    println!(
        "{:?} {:?} {} {}",
        replaced::C(2),
        D(3),
        D(3) == D(4),
        D::DERIVED
    );
}
