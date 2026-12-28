//! What is destroyed when an iterator is only partly used.

struct N(i32);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
fn main() {
    let v = vec![N(1), N(2), N(3)];
    let mut it = v.into_iter();
    let f = it.next();
    println!("len {}", it.len());
    drop(it);
    println!("x");
    drop(f);
    let v = vec![N(4), N(5)];
    drop(v);
    let b: Box<[N]> = vec![N(6)].into();
    drop(b);
    let a = [N(7), N(8)];
    let mut i = a.into_iter();
    i.next();
    println!("y");
}
