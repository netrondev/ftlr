//! Casts of pointers to types without a size.

use std::ffi::OsStr;
fn f<T: ?Sized>(p: *const T, n: usize) -> *const T {
    unsafe { p.byte_sub(n) }
}
struct In<T: ?Sized> {
    a: usize,
    d: T,
}
fn g<T: ?Sized>(p: *const T) -> *const In<T> {
    p as *const In<T>
}
fn h<T: ?Sized>(p: *const T) -> *const In<T> {
    unsafe { p.byte_sub(0) as *const In<T> }
}
fn main() {
    let o = OsStr::new("hello");
    println!("{}", std::mem::size_of_val(&f(o as *const OsStr, 0)));
    println!("{:?}", unsafe { &*f(o as *const OsStr, 0) });
    println!("{}", unsafe {
        std::mem::size_of_val(&*g(o as *const OsStr))
    });
    println!("{}", unsafe {
        std::mem::size_of_val(&*h(o as *const OsStr))
    });
}
