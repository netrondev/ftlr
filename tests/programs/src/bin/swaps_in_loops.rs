//! Assignments to several places at once: all values are made before any is stored.
const fn fib(n: u32) -> u64 {
    let (mut a, mut b, mut k) = (0, 1, 0);
    while k < n {
        (a, b) = (b, a + b);
        k += 1;
    }
    a
}
const F: u64 = fib(20);
fn main() {
    let n = std::env::args().count() as u32 + 19;
    println!("{F} {}", fib(n));
    let (mut x, mut y) = (n, 5u32);
    (x, y) = (y, x);
    println!("{x} {y}");
    let mut l = [1, 2, 3];
    (l[0], l[1], l[2]) = (l[2], l[0], l[1]);
    println!("{l:?}");
    let (mut s, mut t) = (String::from("s"), String::from("t"));
    (s, t) = (t, s);
    println!("{s} {t}");
    const S: [u8; 3] = {
        let mut l = [1, 2, 3];
        (l[0], l[1], l[2]) = (l[2], l[0], l[1]);
        l
    };
    println!("{S:?}");
}
