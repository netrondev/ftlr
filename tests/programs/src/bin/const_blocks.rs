//! `const { .. }` is evaluated before the program runs, also with the parameters of the item around it.
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
static COUNT: AtomicUsize = AtomicUsize::new(0);
struct Big<T, const N: usize>([T; N]);
impl<T, const N: usize> Big<T, N> {
    const SIZE: usize = size_of::<T>() * N;
    fn table() -> &'static [usize; 4] {
        const { &[N, size_of::<T>(), Self::SIZE, N + 1] }
    }
    fn check() -> usize {
        const {
            assert!(N > 0, "no elements");
            assert!(size_of::<T>() < 100)
        };
        const { N * 2 }
    }
}
const fn fib(n: u32) -> u64 {
    let (mut a, mut b, mut k) = (0, 1, 0);
    while k < n {
        (a, b) = (b, a + b);
        k += 1;
    }
    a
}
fn list<T>() -> [Option<Box<T>>; 5] {
    [const { None }; 5]
}
fn vecs() -> [Vec<String>; 3] {
    [const { Vec::new() }; 3]
}
thread_local! { static T: Cell<u64> = const { Cell::new(fib(20)) }; }
fn main() {
    println!(
        "{:?} {:?}",
        Big::<u16, 3>::table(),
        Big::<String, 1>::table()
    );
    println!("{} {}", Big::<u8, 3>::check(), Big::<[u8; 99], 7>::check());
    println!("{}", const { fib(80) });
    let f = |x: u64| x + const { fib(10) + 1 };
    println!(
        "{} {}",
        f(1),
        list::<u8>().iter().filter(|x| x.is_none()).count()
    );
    let mut v = vecs();
    v[1].push("one".into());
    println!("{v:?}");
    T.with(|t| {
        t.set(t.get() + 1);
        println!("{}", t.get())
    });
    let r: &'static [u64] = const { &[fib(3), fib(30)] };
    println!("{r:?}");
    let c = const { Cell::new(5) };
    c.set(6);
    let d = const { Cell::new(5) };
    println!("{} {}", c.get(), d.get());
    match 21u64 {
        x if x == const { fib(8) } => println!("yes"),
        _ => println!("no"),
    }
    let s = const {
        let mut s = 0;
        let mut k = 0;
        while k < 10 {
            s += k;
            k += 1;
        }
        s
    };
    println!("{s}");
    COUNT.fetch_add(const { 1 + 2 }, SeqCst);
    println!("{}", COUNT.load(SeqCst));
}
