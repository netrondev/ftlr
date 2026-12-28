//! Arrays that are taken apart by patterns.

struct D(u32);
impl Drop for D {
    fn drop(&mut self) {
        println!("drop {}", self.0)
    }
}
fn main() {
    let a = [D(0), D(1), D(2), D(3)];
    {
        let [x, r @ .., _] = a;
        println!("{} {}", x.0, r.len());
    }
    println!("end");
    let a = [D(5), D(6), D(7)];
    match a {
        [_, r @ ..] => println!("{}", r[0].0),
    }
    println!("end");
}
