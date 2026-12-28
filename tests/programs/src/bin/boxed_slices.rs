//! Arrays that become slices, also in a `Box`.

fn g<T: Copy, const N: usize>(b: Box<[T; N]>) -> usize {
    (b as Box<[T]>).len()
}
fn h<T, const N: usize>(b: &[T; N]) -> usize {
    let s: &[T] = b;
    s.len()
}
fn main() {
    println!("{}", h(&[1, 2, 3]));
    println!("{}", g(Box::new([1, 2, 3])));
    let b: Box<[i32]> = Box::new([1, 2, 3, 4]);
    println!("{}", b.len());
    println!("{}", b.into_vec().len());
    println!("{}", [1, 2, 3].into_iter().count());
    for x in [7, 8] {
        println!("{x}");
    }
}
