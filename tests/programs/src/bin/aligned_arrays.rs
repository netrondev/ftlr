//! Arrays of types with a large alignment.

#[derive(Clone, Copy, Debug)]
#[repr(align(16))]
struct A(u64);
#[derive(Clone, Copy, Debug)]
#[repr(C, align(64))]
struct B(u8, u32);
fn main() {
    let v = [A(1), A(2)];
    let i = v.into_iter();
    println!("{} {}", size_of_val(&i), i.len());
    for v in [A(3), A(4)] {
        println!("{v:?}")
    }
    for v in [B(1, 2), B(3, 4)] {
        println!("{v:?}")
    }
    let x = Some(A(7));
    println!("{x:?} {}", size_of_val(&x));
    for v in [5u128, 6] {
        println!("{v}")
    }
}
