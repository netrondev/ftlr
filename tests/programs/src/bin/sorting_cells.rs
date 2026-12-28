//! Sorting must not lose changes that a comparison makes in the elements.
use std::cell::Cell;
struct C {
    val: i32,
    count: Cell<u32>,
}
fn run<const STABLE: bool>(len: usize, seed: u32) -> bool {
    let mut s = seed;
    let mut l: Vec<C> = (0..len)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            C {
                val: (s % 1000) as i32,
                count: Cell::new(0),
            }
        })
        .collect();
    let mut n = 0u64;
    let f = |a: &C, b: &C| {
        a.count.replace(a.count.get() + 1);
        b.count.replace(b.count.get() + 1);
        n += 1;
        a.val.cmp(&b.val)
    };
    if STABLE {
        l.sort_by(f)
    } else {
        l.sort_unstable_by(f)
    }
    let t: u64 = l.iter().map(|c| c.count.get() as u64).sum();
    if t != n * 2 {
        println!("len {len} stable {STABLE}: {t} and not {}", n * 2);
    }
    t == n * 2 && l.is_sorted_by(|a, b| a.val <= b.val)
}
fn main() {
    let mut bad = 0;
    for len in [
        2, 3, 5, 8, 12, 16, 20, 21, 24, 32, 33, 35, 50, 100, 500, 2000,
    ] {
        bad += !run::<true>(len, 77) as u32 + !run::<false>(len, 77) as u32;
    }
    println!("{bad} wrong");
}
