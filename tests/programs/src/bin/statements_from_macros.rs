//! Statements that a macro gets as `$s:stmt`, with nothing after them.

macro_rules! m { ($s:stmt) => { $s println!("after"); }; }
macro_rules! two { ($a:stmt; $b:stmt) => { $a $b; }; }
macro_rules! all { ($($s:stmt;)*) => { $($s)* }; }
macro_rules! val { ($s:stmt) => { { $s } }; }
fn main() {
    let mut x = 1;
    m!(x += 1);
    println!("{x}");
    m!(let y = x * 3);
    m!(println!("in {y}"));
    m!(if x == 2 { println!("two") });
    m!(fn inner() -> u8 { 4 });
    println!("{} {y}", inner());
    two!(x = 7; println!("{}", x));
    all! { let a = 1; let b = a + 1; println!("{a} {b}"); x = b; }
    println!("{x} {}", val!(x + 1));
}
