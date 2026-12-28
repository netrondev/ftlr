//! What closures take by value and by reference.

#[derive(Debug)]
struct Pair<'a> {
    n: &'a u32,
    text: String,
    m: &'a mut Vec<u32>,
}
fn both(p: &mut Pair) -> usize {
    p.m.push(9);
    p.text.len()
}
fn main() {
    let (a, b) = (5u32, 6u32);
    let mut v = vec![1u32];
    let t = (&a, "t".repeat(20));
    let f = || match t {
        (&x, _) if x > 4 => x + 1,
        (&x, ref s) => x + s.len() as u32,
    };
    println!("{} {}", f(), f());
    println!("{:?}", t);
    let mut p = Pair {
        n: &b,
        text: "p".repeat(25),
        m: &mut v,
    };
    let mut g = |k: u32| {
        let r = both(&mut p);
        p.m.push(k);
        *p.n + r as u32 + p.m.len() as u32
    };
    println!("{} {}", g(1), g(2));
    println!("{:?}", p);
    let mut h = |k: u32| {
        p.m.push(k);
        let r = both(&mut p);
        let Pair { n: &z, .. } = p;
        p.m.push(z);
        z + r as u32
    };
    println!("{} {}", h(1), h(2));
    println!("{:?}", p);
    let mut one = 1;
    let q = &mut one;
    let mut s = || {
        *q += 10;
        let r = &mut *q;
        *r += 100;
    };
    s();
    s();
    println!("{q}");
    // It is moved away.
    let mut other = vec![1, 2];
    let moved = Pair {
        n: &b,
        text: "m".repeat(25),
        m: &mut other,
    };
    let once = || {
        let m = moved.m;
        m.push(3);
        println!("{}", moved.text);
        m.len()
    };
    println!("{}", once());
    let o = Some((&a, String::from("in an option, long enough")));
    let c = || {
        if let Some((&n, _)) = o { n } else { 0 }
    };
    println!("{} {} {:?}", c(), c(), o);
    let arr = [(&a, vec![1, 2, 3]), (&b, vec![4])];
    let d = || {
        let &[(&x, _), (&y, ref w)] = &arr;
        x * y + w.len() as u32
    };
    println!("{} {} {:?}", d(), d(), arr);
}
