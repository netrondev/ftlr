//! How floats are shown, comparisons, and sorting.

fn dbg(a: f64) -> bool {
    let abs = a.abs();
    abs >= 1e16 || (abs != 0.0 && abs < 1e-4)
}
fn it<I: Iterator<Item = i32>>(i: I) -> usize {
    let mut n = 0;
    for x in i {
        n += x as usize;
    }
    n
}
fn main() {
    println!("{} {} {}", dbg(2.5), 2.5f64 >= 1e16, 2.5f64 < 1e-4);
    println!("{} {}", 1e16f64, 1e-4f64);
    let mut v = vec![(3, 'x'), (1, 'y')];
    v.sort_by(|a, b| a.0.cmp(&b.0));
    println!("{:?}", v);
    println!("{}", it(v.iter().map(|p| p.0)));
    let mut p = v.into_iter().peekable();
    println!("{:?}", p.peek());
    println!("{:?}", p.next());
    println!("{:?}", p.next());
    println!("{:?}", p.next());
    let mut n = 0usize;
    {
        let r = &mut n;
        for _ in 0..3 {
            *r += 1;
        }
    }
    println!("{n}");
}
