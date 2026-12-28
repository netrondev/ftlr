// Enums, layouts, traits, closures, slices, drops, statics.
use std::cell::{Cell, RefCell};
use std::collections::*;
use std::fmt::{self, Debug, Display};
use std::hint::black_box as bb;
use std::rc::{Rc, Weak};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Expr { Num(i64), Neg(Box<Expr>), Bin(Box<Expr>, char, Box<Expr>), Var(String), Unit, Three([u8; 3]), Five { a: u8, b: u32 } }
fn eval(e: &Expr, env: &BTreeMap<String, i64>) -> Result<i64, String> {
    Ok(match e {
        Expr::Num(n) => *n,
        Expr::Neg(e) => -eval(e, env)?,
        Expr::Bin(a, op, b) => {
            let (a, b) = (eval(a, env)?, eval(b, env)?);
            match op { '+' => a + b, '-' => a - b, '*' => a * b, '/' => a.checked_div(b).ok_or("div by zero")?, _ => return Err(format!("bad op {op}")) }
        }
        Expr::Var(v) => *env.get(v).ok_or_else(|| format!("unbound {v}"))?,
        Expr::Unit => 0,
        Expr::Three([a, b, c]) => *a as i64 * 100 + *b as i64 * 10 + *c as i64,
        Expr::Five { a, b } => *a as i64 + *b as i64,
    })
}
trait Shape { fn area(&self) -> f64; fn name(&self) -> String { "shape".into() } }
struct Sq(f64); struct Circle { r: f64 }
impl Shape for Sq { fn area(&self) -> f64 { self.0 * self.0 } fn name(&self) -> String { "sq".into() } }
impl Shape for Circle { fn area(&self) -> f64 { 3.0 * self.r * self.r } }
struct Noisy(&'static str);
impl Drop for Noisy { fn drop(&mut self) { println!("drop {}", self.0); } }
#[repr(C)] #[derive(Debug, Clone, Copy, Default)] struct P3 { a: u8, b: u8, c: u8 }
#[repr(C)] #[derive(Debug, Clone, Copy, Default)] struct Mix { a: f32, b: i32, c: f64 }
#[repr(C)] #[derive(Debug, Clone, Copy, Default)] struct Big { a: [u64; 5] }
#[repr(C)] #[derive(Debug, Clone, Copy, Default)] struct F2 { a: f32, b: f32 }
extern "C" fn c_abi(a: P3, b: Mix, c: Big, d: F2, e: i8, f: bool, g: i128) -> Mix {
    Mix { a: a.a as f32 + a.b as f32 + a.c as f32 + d.a, b: b.b + e as i32 + f as i32 + g as i32, c: b.c + c.a[4] as f64 + d.b as f64 }
}
extern "C" fn c_p3(x: P3) -> P3 { P3 { a: x.c, b: x.a, c: x.b } }
extern "C" fn c_big(x: Big, n: u64) -> Big { let mut x = x; x.a[3] += n; x }
#[repr(align(64))] #[derive(Debug)] struct Aligned(u8);
static TABLE: [(&str, fn(i32) -> i32); 3] = [("inc", |x| x + 1), ("dbl", |x| x * 2), ("neg", |x| -x)];
static mut COUNTER: u32 = 5;
static NAMES: &[&[&str]] = &[&["a", "bc"], &[], &["def"]];
const NICHE: [Option<char>; 3] = [Some('x'), None, Some('é')];
fn compose<A, B, C>(f: impl Fn(A) -> B, g: impl Fn(B) -> C) -> impl Fn(A) -> C { move |x| g(f(x)) }
fn boxed(n: i32) -> Box<dyn FnMut(i32) -> i32> { let mut acc = n; Box::new(move |x| { acc += x; acc }) }
struct Matrix<const R: usize, const C: usize>([[i32; C]; R]);
impl<const R: usize, const C: usize> Display for Matrix<R, C> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { for r in &self.0 { writeln!(f, "{:>4?}", r)?; } Ok(()) }
}
#[derive(Debug)] struct Node { v: i32, kids: RefCell<Vec<Rc<Node>>>, up: RefCell<Weak<Node>> }
fn show<T: Debug + ?Sized>(t: &T) { println!("{t:?} {}", std::mem::size_of_val(t)); }
#[repr(i8)] #[derive(Debug, Clone, Copy)] enum Small { A = -5, B = 3, C = 100 }
fn small(s: Small) -> &'static str { match s { Small::A => "a", Small::B => "b", Small::C => "c" } }
fn ret_small(x: i32) -> (i8, bool, Option<bool>) { (x as i8, x > 3, if x == 2 { None } else { Some(x > 5) }) }

fn main() {
    use Expr::*;
    let mut env = BTreeMap::new(); env.insert("x".to_string(), 7);
    let e = Bin(Box::new(Neg(Box::new(Num(3)))), '*', Box::new(Bin(Box::new(Var("x".into())), '+', Box::new(Three([1, 2, 3])))));
    println!("{e:?} = {:?}", eval(&e, &env));
    println!("{:?} {:?}", eval(&Var("y".into()), &env), eval(&Bin(Box::new(Num(1)), '/', Box::new(Unit)), &env));
    println!("{:?} {:?} {}", e.clone() == e, e.partial_cmp(&Five { a: 1, b: 2 }), std::mem::size_of::<Expr>());
    let shapes: Vec<Box<dyn Shape>> = vec![Box::new(Sq(2.0)), Box::new(Circle { r: 1.5 })];
    for s in &shapes { println!("{} {:.2}", s.name(), s.area()); }
    { let _a = Noisy("a"); let b = Noisy("b"); let v = vec![Noisy("v1"), Noisy("v2")]; std::mem::forget(b); drop(v); println!("end"); }
    let p = c_p3(bb(P3 { a: 1, b: 2, c: 3 }));
    println!("{p:?} {:?}", c_abi(p, Mix { a: 1.0, b: 2, c: 3.0 }, Big { a: [1, 2, 3, 4, 5] }, F2 { a: 0.5, b: 0.25 }, -7, true, 1 << 3));
    println!("{:?}", c_big(bb(Big { a: [9; 5] }), 4));
    let al = Aligned(3); println!("{al:?} {}", &al as *const _ as usize % 64);
    for (n, f) in TABLE.iter() { print!("{n}={} ", f(bb(21))); }
    unsafe { COUNTER += 1; let c = COUNTER; println!("{c}"); }
    println!("{NAMES:?} {NICHE:?}");
    println!("{}", compose(|x: i32| x as f64 / 4.0, |y| format!("<{y}>"))(bb(10)));
    let mut b = boxed(10); b(5); println!("{}", b(6));
    print!("{}", Matrix([[1, -2, 3], [40, 50, 60]]));
    let leaf = Rc::new(Node { v: 3, kids: RefCell::default(), up: RefCell::default() });
    let root = Rc::new(Node { v: 5, kids: RefCell::new(vec![leaf.clone()]), up: RefCell::default() });
    *leaf.up.borrow_mut() = Rc::downgrade(&root);
    println!("{} {:?} {} {}", leaf.v, leaf.up.borrow().upgrade().map(|p| p.v), Rc::strong_count(&leaf), root.kids.borrow().len());
    show("héllo"); show(&[1u16, 2, 3][..]); show(&(1u8, 2u64, 'c')); show(&[[0.5f32; 2]; 2]);
    for s in [Small::A, Small::B, Small::C] { print!("{}{} ", small(bb(s)), s as i32); }
    for x in 1..8 { print!("{:?}", ret_small(bb(x))); }
    println!();
    let c = Cell::new(5); c.set(c.get() * 2); println!("{c:?}");
    let s = "The quick brown fox jumps over the lazy dog — ünïcödé";
    let mut words: Vec<&str> = s.split_whitespace().collect(); words.sort_by_key(|w| (w.len(), *w));
    println!("{words:?} {} {:?} {:?}", s.to_uppercase(), s.find("lazy"), s.char_indices().rev().nth(3));
    let mut m: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, w) in s.split(' ').cycle().take(1000).enumerate() { m.entry(w.to_lowercase()).or_default().push(i); }
    let mut k: Vec<_> = m.iter().map(|(k, v)| (k.as_str(), v.len(), v.iter().sum::<usize>())).collect(); k.sort();
    println!("{k:?}");
    let set: HashSet<i32> = (0..500).map(|x| x * x % 97).collect(); let mut l: Vec<_> = set.into_iter().collect(); l.sort_unstable_by(|a, b| b.cmp(a)); println!("{l:?}");
    let mut heap: BinaryHeap<_> = (0..20).map(|x| (x * 7) % 11).collect(); while let Some(x) = heap.pop() { print!("{x} "); }
    let mut bt = BTreeMap::new(); for i in 0..300u32 { bt.insert(i.wrapping_mul(2654435761) % 1000, i); } for i in 0..100 { bt.remove(&(i * 3)); }
    println!("{:?}", bt.range(100..200).collect::<Vec<_>>());
    let mut v: Vec<u64> = (0..5000).map(|i: u64| i.wrapping_mul(0x9e3779b97f4a7c15) >> 40).collect(); let mut w = v.clone(); v.sort(); w.sort_unstable(); println!("{} {:?}", v == w, &v[..5]);
    let d: VecDeque<_> = (0..10).chain(5..8).filter(|x| x % 2 == 1).collect(); println!("{d:?} {:?}", d.iter().rev().zip("abc".chars()).collect::<Vec<_>>());
    println!("{:?}", (1..=5).flat_map(|x| (0..x).map(move |y| x * y)).fold(String::new(), |a, x| a + &x.to_string() + ","));
    println!("{:?} {:?}", "12x".parse::<i32>(), "0.1".parse::<f64>().map(|x| x + 0.2));
    println!("{:?}", [3u8; 40].iter().map(|&x| x as u32).sum::<u32>());
    let r: Result<Vec<i32>, _> = "1 2 z".split(' ').map(str::parse).collect(); println!("{r:?}");
    println!("{:>8}|{:<6}|{:^7}|{:+}|{:#06x}|{:08.3}", "ab", 12, 'c', 5, 255, -1.5);
}
