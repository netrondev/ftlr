//! Values that tell what happens to them, and functions where the order depends on the edition.
use std::cell::Cell;

thread_local!(static LEFT: Cell<u32> = const { Cell::new(0) });
fn step() {
    let n = LEFT.with(|l| l.replace(l.get().wrapping_sub(1)));
    if n == 0 {
        println!("  panic");
        panic!();
    }
}
/// Runs it to the end, and then with a panic in each of its steps.
pub fn run(name: &str, f: fn()) {
    const MOST: u32 = 1000;
    println!("{}", name);
    LEFT.with(|l| l.set(MOST));
    f();
    for n in 0..MOST - LEFT.with(|l| l.get()) {
        println!("{} {}", name, n);
        LEFT.with(|l| l.set(n));
        assert!(std::panic::catch_unwind(f).is_err());
    }
}

pub struct D(u32);
impl Drop for D {
    fn drop(&mut self) {
        println!("  drop {}", self.0);
    }
}
impl D {
    pub fn yes(&self) -> bool {
        step();
        println!("  {}?", self.0);
        self.0 % 2 == 0
    }
    pub fn number(&self) -> u32 {
        step();
        println!("  number {}", self.0);
        self.0
    }
}
pub fn d(n: u32) -> D {
    step();
    println!("  new {}", n);
    D(n)
}
pub fn pair(a: D, b: D) -> D {
    step();
    println!("  pair {} {}", a.0, b.0);
    if a.0 % 3 == 0 {
        b
    } else {
        a
    }
}
pub fn some(on: bool, x: D) -> Option<D> {
    step();
    if on {
        Some(x)
    } else {
        None
    }
}

/// What `if let` looks at lives to the end of the statement.
pub fn conditions() -> D {
    if let Some(x) = some(d(1).yes(), d(2)) {
        x.yes();
    } else {
        d(3);
    }
    let n = if let Some(x) = some(d(4).yes(), d(5)) {
        x.number()
    } else {
        1
    } + d(6).number();
    if n > 3 && d(7).yes() || d(8).yes() {
        d(9);
    }
    d(10)
}
/// Temporaries at the end of a block outlive its variables.
pub fn ends() -> D {
    let n = {
        let x = d(1);
        x.number() + d(2).number()
    };
    let y = d(n);
    pair(d(4), some(y.yes() || d(5).yes(), d(6)).unwrap_or(d(7)))
}
