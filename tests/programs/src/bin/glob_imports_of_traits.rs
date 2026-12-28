//! Which traits are visible through `use path::*`.

mod t {
    pub trait Src {
        fn iter(&self) -> std::vec::IntoIter<u32>;
    }
    impl Src for Vec<u32> {
        fn iter(&self) -> std::vec::IntoIter<u32> {
            vec![9, 9].into_iter()
        }
    }
    pub trait Pb {
        fn pb(&self) -> i32 {
            4
        }
    }
    impl Pb for u8 {}
    pub trait Un {
        fn un(&self) -> i32 {
            6
        }
    }
    impl Un for u8 {}
}
mod a {
    pub use super::t::Pb;
    #[allow(unused)]
    use super::t::Src;
    pub(crate) use super::t::Un as _;
    pub fn f(v: &Vec<u32>) -> usize {
        v.iter().map(|x| x as usize).sum()
    }
    pub mod c {
        use super::*;
        pub fn g(v: &Vec<u32>) -> usize {
            v.iter().map(|x| x as usize).sum()
        }
    }
}
mod b {
    use super::a::*;
    pub fn h(v: &Vec<u32>) -> usize {
        v.iter().copied().map(|x| x as usize).sum::<usize>() + (1u8.pb() + 1u8.un()) as usize
    }
}
fn main() {
    let v = vec![1, 2, 3];
    println!("{} {} {}", a::f(&v), a::c::g(&v), b::h(&v));
}
