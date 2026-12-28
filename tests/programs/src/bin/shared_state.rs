//! `Rc`, `Arc`, cells, locks and heaps.

use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicUsize, Ordering},
};
struct Noisy(&'static str);
impl Drop for Noisy {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
static COUNT: AtomicUsize = AtomicUsize::new(3);
static TABLE: [u16; 5] = {
    let mut t = [0; 5];
    let mut i = 0;
    while i < 5 {
        t[i] = (i * i) as u16;
        i += 1;
    }
    t
};
const fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}
const G: u32 = gcd(48, 36);
thread_local! { static LOCAL: Cell<i32> = const { Cell::new(5) }; static NAMES: RefCell<Vec<String>> = RefCell::new(vec!["x".into()]); }
fn once() -> &'static str {
    static O: OnceLock<String> = OnceLock::new();
    O.get_or_init(|| {
        println!("init");
        "once".to_string()
    })
}
trait Shape {
    fn area(&self) -> f64;
    fn name(&self) -> String {
        format!("shape of {:.2}", self.area())
    }
}
struct Sq(f64);
struct Ci {
    r: f64,
}
impl Shape for Sq {
    fn area(&self) -> f64 {
        self.0 * self.0
    }
}
impl Shape for Ci {
    fn area(&self) -> f64 {
        std::f64::consts::PI * self.r.powi(2)
    }
    fn name(&self) -> String {
        "circle".into()
    }
}
enum Tree {
    Leaf,
    Node(Box<Tree>, i32, Box<Tree>),
}
impl Tree {
    fn insert(self, v: i32) -> Tree {
        match self {
            Tree::Leaf => Tree::Node(Box::new(Tree::Leaf), v, Box::new(Tree::Leaf)),
            Tree::Node(l, x, r) if v < x => Tree::Node(Box::new(l.insert(v)), x, r),
            Tree::Node(l, x, r) => Tree::Node(l, x, Box::new(r.insert(v))),
        }
    }
    fn walk(&self, f: &mut impl FnMut(i32)) {
        if let Tree::Node(l, x, r) = self {
            l.walk(f);
            f(*x);
            r.walk(f);
        }
    }
}
struct Fib {
    a: u64,
    b: u64,
}
impl Iterator for Fib {
    type Item = u64;
    fn next(&mut self) -> Option<u64> {
        let r = self.a;
        (self.a, self.b) = (self.b, self.a + self.b);
        Some(r)
    }
}
fn classify(v: &[i32]) -> &'static str {
    match v {
        [] => "empty",
        [x] if *x < 0 => "one negative",
        [_] => "one",
        [a, .., b] if a == b => "same ends",
        [_, rest @ ..] => {
            if rest.len() > 2 {
                "long"
            } else {
                "short"
            }
        }
    }
}
fn range(n: u32) -> &'static str {
    match n {
        0 => "zero",
        1..=9 => "digit",
        10 | 20 | 30 => "tens",
        x if x % 2 == 0 => "even",
        _ => "odd",
    }
}
fn let_else(s: &str) -> Option<i32> {
    let Some((a, b)) = s.split_once('=') else {
        return None;
    };
    let a: i32 = a.parse().ok()?;
    Some(a + b.len() as i32)
}
struct Grid<const W: usize, const H: usize> {
    c: [[u8; W]; H],
}
impl<const W: usize, const H: usize> Grid<W, H> {
    fn total(&self) -> usize {
        self.c.iter().flatten().map(|&x| x as usize).sum::<usize>() * W * H
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
enum Op {
    Add = b'+',
    Sub = b'-',
    Mul = b'*',
}
fn main() {
    let _a = Noisy("a");
    {
        let _b = Noisy("b");
        let c = Noisy("c");
        drop(c);
        println!("end of block");
    }
    let v = vec![Noisy("v1"), Noisy("v2")];
    let mut it = v.into_iter();
    let first = it.next();
    println!("took one");
    drop(it);
    drop(first);
    COUNT.fetch_add(4, Ordering::SeqCst);
    println!("{} {:?} {G}", COUNT.load(Ordering::Relaxed), TABLE);
    LOCAL.with(|l| l.set(l.get() + 1));
    LOCAL.set(LOCAL.get() * 2);
    println!("{}", LOCAL.get());
    NAMES.with_borrow_mut(|n| n.push("y".into()));
    NAMES.with_borrow(|n| println!("{n:?}"));
    println!("{} {}", once(), once());
    let shapes: Vec<Box<dyn Shape>> = vec![Box::new(Sq(1.5)), Box::new(Ci { r: 2.0 })];
    for s in &shapes {
        println!("{} {:.3}", s.name(), s.area());
    }
    println!("{:.4}", shapes.iter().map(|s| s.area()).fold(0.0, f64::max));
    let mut t = Tree::Leaf;
    for x in [5, 2, 8, 1, 9, 3] {
        t = t.insert(x);
    }
    let mut out = vec![];
    t.walk(&mut |x| out.push(x));
    println!("{out:?}");
    println!(
        "{:?}",
        Fib { a: 0, b: 1 }
            .skip(5)
            .step_by(2)
            .take_while(|&x| x < 1000)
            .collect::<Vec<_>>()
    );
    for v in [&[][..], &[-1], &[1], &[1, 2, 1], &[1, 2, 3, 4], &[1, 2]] {
        print!("{} | ", classify(v));
    }
    println!();
    for n in [0, 5, 20, 44, 45] {
        print!("{} ", range(n));
    }
    println!();
    println!(
        "{:?} {:?} {:?}",
        let_else("12=abc"),
        let_else("x=1"),
        let_else("nothing")
    );
    println!(
        "{}",
        Grid::<3, 2> {
            c: [[1, 2, 3], [4, 5, 6]]
        }
        .total()
    );
    let mut h = BinaryHeap::new();
    for x in [3, 1, 4, 1, 5] {
        h.push(Reverse(x));
    }
    while let Some(Reverse(x)) = h.pop() {
        print!("{x} ");
    }
    println!();
    let m = Arc::new(Mutex::new(0));
    let hs: Vec<_> = (0..4)
        .map(|i| {
            let m = Arc::clone(&m);
            std::thread::spawn(move || {
                for _ in 0..1000 {
                    *m.lock().unwrap() += i;
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    println!("{}", *m.lock().unwrap());
    let r = 'outer: loop {
        for i in 0.. {
            if i * i > 200 {
                break 'outer i;
            }
        }
    };
    println!("{r}");
    println!(
        "{:?} {} {:?}",
        Op::Add,
        Op::Sub as u8 as char,
        Op::Mul.max(Op::Add)
    );
    let s: BTreeSet<char> = "hello world"
        .chars()
        .filter(|c| c.is_alphabetic())
        .collect();
    println!("{}", s.iter().collect::<String>());
    let mut words = vec!["pear", "fig", "apple", "kiwi"];
    words.sort_by_key(|w| (w.len(), *w));
    println!(
        "{words:?} {:?}",
        words.binary_search_by_key(&4, |w| w.len()).is_ok()
    );
    println!(
        "{:?}",
        words
            .iter()
            .zip(1..)
            .map(|(w, i)| format!("{i}{w}"))
            .collect::<Vec<_>>()
            .concat()
    );
    println!(
        "{:?}",
        [1, 2, 3, 4, 5, 6, 7]
            .chunks(3)
            .map(|c| c.iter().sum::<i32>())
            .collect::<Vec<_>>()
    );
    println!("{:?}", [3, 1, 2].iter().max_by(|a, b| a.cmp(b)));
    println!(
        "{} {} {}",
        i32::MAX.wrapping_add(1),
        250u8.saturating_add(10),
        (-17i64).div_euclid(5)
    );
    println!(
        "{:?} {:?}",
        "1.5e3".parse::<f64>(),
        "abc".parse::<f32>().is_err()
    );
    println!(
        "{:>8}|{:<8}|{:^8}|{:+}|{:08.2}|{:#010x}|{:e}",
        "ab", "cd", "ef", 5, -3.14159, 255, 1234.5
    );
    println!("{0} {1} {0} {name}", 1, 2, name = "n");
    let w = 7;
    println!("{:>w$} {:>1$} {:.*}", 1, 5, 2, 1.23456);
    println!("{:?} {:?}", "tab\t\u{1F600}é\0", 'x');
    println!("{:?} {:?}", Some(&Ok::<i32, ()>(3)), (1, "a", [1u8; 3]));
    let c = std::panic::Location::caller().line() > 0;
    println!("{c}");
    let text = String::from_utf8_lossy(&[72, 105, 0xff, 33]);
    println!("{text} {}", text.replace("Hi", "Yo").to_lowercase());
    println!(
        "{}",
        std::mem::size_of::<Option<Box<i32>>>()
            + std::mem::size_of::<Option<Option<bool>>>()
            + std::mem::size_of::<(u8, u32, u16)>()
    );
}
