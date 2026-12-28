//! A statement that only names a variable moves it, also into a closure.
struct D(u32);
impl Drop for D {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct S {
    a: D,
    b: u32,
    c: D,
}
fn main() {
    let v = D(1);
    let f = move || {
        v;
        println!("in f");
    };
    println!("made");
    f();
    let v = D(2);
    let f = || {
        v;
        println!("in f");
    };
    println!("made");
    f();
    let v = D(3);
    let f = || {
        _ = v;
        println!("in f");
    };
    f();
    println!("still {}", v.0);
    let s = S {
        a: D(4),
        b: 5,
        c: D(6),
    };
    let f = || {
        s.a;
        s.b;
        println!("in f");
    };
    println!("made");
    f();
    println!("still {}", s.c.0);
    let n = 5;
    let r = &n;
    let f = || {
        n;
        *r;
        r;
        println!("in f");
    };
    f();
    println!("{}", size_of_val(&f));
}
