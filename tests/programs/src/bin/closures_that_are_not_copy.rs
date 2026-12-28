//! Closures that own something are no copies of themselves.

use std::rc::Rc;
struct D(i32);
impl Drop for D {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
fn once<F: FnOnce(i32)>(f: F) {
    f(22)
}
fn copy<T: Copy>(x: &T) -> T {
    *x
}
fn main() {
    let a = Box::new(D(1));
    let f = move |n| println!("{}", a.0 + n);
    let g = move || {
        once(f);
    };
    g();
    let a = Box::new(D(2));
    let f = move |n| println!("{}", a.0 + n);
    let g = || once(f);
    let h = move || g();
    h();
    let a = Box::new(D(3));
    let f = move |n: i32| println!("{}", a.0 + n);
    let p = (1, Some(f));
    let g = move || {
        if let Some(f) = p.1 {
            once(f)
        }
    };
    g();
    let r = Rc::new(5);
    let q = r.clone();
    let f = move |n: i32| *q + n;
    let v = [f.clone(), f.clone()].to_vec();
    println!(
        "{} {}",
        v.iter().map(|f| f(1)).sum::<i32>(),
        Rc::strong_count(&r)
    );
    let mut w = vec![f.clone(); 3];
    w.extend_from_slice(&v);
    println!("{} {}", w.len(), Rc::strong_count(&r));
    let x: Vec<_> = w.iter().cloned().collect();
    println!("{}", Rc::strong_count(&r));
    drop((v, w));
    println!("{}", Rc::strong_count(&r));
    drop(x);
    println!("{}", Rc::strong_count(&r));
    let y = Some(f).clone();
    println!("{} {}", Rc::strong_count(&r), y.is_some());
    drop(y);
    println!("{}", Rc::strong_count(&r));
    let k = 7;
    let s = "text";
    let c = move |n: i32| (k + n, s);
    let (d, e) = (copy(&c), c);
    println!("{:?} {:?} {:?}", c(1), d(2), e(3));
    let z = [c; 3];
    println!("{:?}", z[2](1));
    let g = move || once(|n| println!("{:?}", c(n)));
    g();
    g();
    let mut n = 0;
    let mut inc = || {
        n += 1;
        n
    };
    let mut twice = || inc() + inc();
    println!("{}", twice());
    println!("{}", twice());
    println!("{n}");
}
