//! Values that come round a loop or from two ways.
use std::cell::Cell;
use std::hint::black_box as bb;
#[inline(never)]
fn touch(c: &Cell<i32>) {
    c.set(c.get() + 1);
}
#[inline(never)]
fn field(a: &Cell<i32>, src: &(i32, i32), n: usize) -> i32 {
    let local: (Cell<i32>, Cell<i32>) =
        unsafe { std::ptr::read(src as *const (i32, i32) as *const _) };
    let mut cur = a;
    let mut s = local.0.get();
    for _ in 0..n {
        local.1.set(7);
        touch(cur);
        s = s * 10 + local.1.get();
        cur = &local.1;
    }
    s
}
#[inline(never)]
fn element(a: &Cell<i32>, src: &[i32; 8], n: usize, k: usize) -> i32 {
    let local: [Cell<i32>; 8] = unsafe { std::ptr::read(src as *const [i32; 8] as *const _) };
    let mut cur = a;
    let mut s = 0;
    for _ in 0..n {
        local[3].set(7);
        cur.set(cur.get() + 1);
        s = s * 10 + local[3].get();
        cur = &local[k];
    }
    s
}
#[inline(never)]
fn element_call(a: &Cell<i32>, src: &[i32; 8], n: usize, k: usize) -> i32 {
    let local: [Cell<i32>; 8] = unsafe { std::ptr::read(src as *const [i32; 8] as *const _) };
    let mut cur = a;
    let mut s = 0;
    for _ in 0..n {
        local[3].set(7);
        touch(cur);
        s = s * 10 + local[3].get();
        cur = &local[k & 7];
    }
    s
}
fn main() {
    let a = Cell::new(0);
    println!("{}", field(&a, bb(&(4, 5)), bb(5)));
    println!("{}", element(&a, bb(&[0; 8]), bb(5), bb(3)));
    println!("{}", element_call(&a, bb(&[0; 8]), bb(5), bb(3)));
}
