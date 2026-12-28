//! When the two sides of `&&` and `||` destroy their temporaries.
struct P(u32);
impl Drop for P {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
impl P {
    fn yes(&self) -> bool {
        println!("test {}", self.0);
        true
    }
    fn no(&self) -> bool {
        println!("test {}", self.0);
        false
    }
}
fn main() {
    if P(1).yes() && P(2).yes() {
        println!("then");
    }
    if P(3).yes() && P(4).yes() && P(5).yes() {
        println!("then");
    }
    if (P(6).no() || P(7).yes()) && P(8).no() {
        println!("then");
    } else {
        println!("else");
    }
    let x = P(9).yes() && P(10).yes();
    println!("{x}");
    while P(11).yes() && P(12).yes() {
        println!("in");
        break;
    }
    let y = P(13).yes() || P(14).yes();
    let z = P(15).no() || P(16).yes() || P(17).yes();
    println!("{y} {z}");
    match P(18).yes() && P(19).yes() {
        true => println!("yes"),
        _ => {}
    }
    if let true = P(20).yes()
        && P(21).yes()
    {
        println!("let");
    }
    if let Some(p) = Some(P(22))
        && P(23).yes()
        && let Some(q) = Some(P(24))
        && P(25).yes()
    {
        println!("chain {} {}", p.0, q.0);
    }
    if !(P(26).yes() && P(27).yes()) {
    } else {
        println!("not");
    }
    assert!(P(28).yes() && P(29).yes());
    let _ = (P(30).yes() && P(31).yes(), P(32).no() || P(33).yes());
}
