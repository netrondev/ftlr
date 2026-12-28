//! `Location::caller` of operators.

use std::{
    collections::HashMap,
    ops::{Add, AddAssign, Deref, Index, IndexMut, Neg},
    panic::Location,
};
#[derive(Clone, Copy)]
struct T(u32);
impl Index<u32> for T {
    type Output = u32;
    #[track_caller]
    fn index(&self, _: u32) -> &u32 {
        println!("index {}", Location::caller());
        &self.0
    }
}
impl IndexMut<u32> for T {
    #[track_caller]
    fn index_mut(&mut self, _: u32) -> &mut u32 {
        println!("index_mut {}", Location::caller());
        &mut self.0
    }
}
impl Add for T {
    type Output = T;
    #[track_caller]
    fn add(self, _: T) -> T {
        println!("add {}", Location::caller());
        self
    }
}
impl AddAssign for T {
    #[track_caller]
    fn add_assign(&mut self, _: T) {
        println!("add_assign {}", Location::caller());
    }
}
impl Neg for T {
    type Output = T;
    #[track_caller]
    fn neg(self) -> T {
        println!("neg {}", Location::caller());
        self
    }
}
impl Deref for T {
    type Target = u32;
    #[track_caller]
    fn deref(&self) -> &u32 {
        println!("deref {}", Location::caller());
        &self.0
    }
}
struct S {
    t: T,
    l: Vec<T>,
}
fn main() {
    let mut s = S {
        t: T(1),
        l: vec![T(2)],
    };
    let a = s.t[1];
    s.t[2] = 5;
    s.t[3] += a;
    let b = (s.t) + (s.l[0]);
    let mut c = -b + s.t;
    c += b;
    let _ = *c + *s.t;
    println!("{}", s.l[0][7]);
    let _ = c.count_ones();
    std::panic::set_hook(Box::new(|i| println!("{}", i.location().unwrap())));
    let m: HashMap<u32, u32> = HashMap::new();
    let k = std::hint::black_box(9usize);
    for n in 0..8 {
        let (m, s) = (&m, &s);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || match n {
            0 => {
                let _ = s.l[k].0;
            }
            1 => {
                let _ = (m)[&3];
            }
            2 => {
                let _ = [1, 2, 3][k];
            }
            3 => {
                let _ = s.l.as_slice()[k].0;
            }
            4 => {
                let _ = "text"[k..].len();
            }
            5 => {
                let _ = 1 / (k - 9);
            }
            6 => {
                let _ = (k as u8 + 250) as u32;
            }
            _ => {
                let _ = &s.l[..k];
            }
        }));
    }
}
