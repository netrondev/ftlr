//! When temporary values are destroyed.

struct D(&'static str);
impl Drop for D {
    fn drop(&mut self) {
        println!("drop {}", self.0)
    }
}
impl std::ops::Deref for D {
    type Target = str;
    fn deref(&self) -> &str {
        self.0
    }
}
struct W<'a> {
    r: &'a str,
    d: &'a D,
}
fn main() {
    let a: (&str, i32) = (&D("tuple"), 1);
    println!("a {}", a.0);
    let n = "x";
    let b = [(n, 1), (&D("array"), 2)];
    println!("b {}", b[1].0);
    let c = W {
        r: &D("struct"),
        d: &D("field"),
    };
    println!("c {} {}", c.r, c.d.0);
    let d: &str = &D("plain");
    println!("d {d}");
    let e: &str = {
        let _x = 1;
        &D("block")
    };
    println!("e {e}");
    let f = &(D("ref tuple"), 2).0;
    println!("f {}", f.0);
    let g = D("call").0.len();
    println!("g {g}");
    let h: &[D] = &[D("slice")];
    println!("h {}", h.len());
    let i = (&(String::from("ring") + "_test")).as_str().len();
    println!("i {i}");
    let k: &str = if n.len() == 1 { &D("if") } else { "" };
    println!("k {k}");
}
