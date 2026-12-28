//! Functions, enums, traits and destructors without the library, as far as that goes.

unsafe extern "C" {
    fn printf(f: *const i8, ...) -> i32;
}
fn fib(n: u32) -> u32 {
    if n < 2 { n } else { fib(n - 1) + fib(n - 2) }
}
enum Shape {
    Circle(i32),
    Rect { w: i32, h: i32 },
    Dot,
}
trait Area {
    fn area(&self) -> i32;
    fn twice(&self) -> i32 {
        self.area() * 2
    }
}
impl Area for Shape {
    fn area(&self) -> i32 {
        match self {
            Shape::Circle(r) => 3 * r * r,
            Shape::Rect { w, h } => w * h,
            Shape::Dot => 0,
        }
    }
}
struct D(i32);
impl Drop for D {
    fn drop(&mut self) {
        show(self.0);
    }
}
fn show(x: i32) {
    unsafe {
        printf(c"%d\n".as_ptr(), x);
    }
}
fn apply<F: Fn(i32) -> i32>(f: F, x: i32) -> i32 {
    f(x)
}
fn give(c: bool) -> i32 {
    let a = D(100);
    let b = D(200);
    if c {
        drop(a);
        return 1;
    }
    let _z = b;
    2
}
fn main() {
    show(fib(20) as i32);
    let mut sum = 0;
    for i in 0..10 {
        if i % 2 == 0 {
            continue;
        }
        sum += i;
    }
    show(sum);
    for s in [Shape::Circle(2), Shape::Rect { w: 3, h: 4 }, Shape::Dot] {
        show(s.twice());
    }
    let k = 7;
    show(apply(|x| x * k, 6));
    let o: &dyn Area = &Shape::Circle(1);
    show(o.area());
    show(give(true));
    show(give(false));
    let v = [5, 3, 9, 1];
    show(*v.iter().max().unwrap());
    show(v.iter().map(|x| x * 2).filter(|x| *x > 5).sum::<i32>());
}
