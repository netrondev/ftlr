//! Adapters behind `dyn Iterator`.

fn main() {
    let v = [1.5f64, 2.0, 3.0];
    let x: Box<dyn Iterator<Item = &f64>> = Box::new(v.iter().rev().skip(1));
    println!("{:?}", x.collect::<Vec<_>>());
    let x: &mut dyn Iterator<Item = (&f64, u8)> = &mut v.iter().skip(1).zip(0..);
    println!("{:?}", x.next());
    let x: Box<dyn Iterator<Item = f64>> = Box::new(v.iter().rev().skip(1).step_by(2).cloned());
    println!("{:?}", x.last());
}
