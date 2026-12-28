//! Places of fields in variants, and `Option` as a slice.
use std::mem::offset_of;
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct R {
    flags: F,
    offset: u32,
    size: u32,
}
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[repr(transparent)]
struct F(u32);
#[repr(u8)]
enum E {
    A(u8),
    B { x: u32, y: u8 },
    C(u64),
}
struct N {
    a: u8,
    b: Option<(u8, u64)>,
    c: In,
}
struct In {
    d: u8,
    e: (u8, u32, [u16; 3]),
}
fn list<T: Copy + std::fmt::Debug>(x: Option<T>) -> Vec<T> {
    let mut y = x;
    for v in y.as_mut_slice() {
        println!("{v:?}");
    }
    x.as_slice().to_vec()
}
fn main() {
    let r = if std::env::args().count() > 0 {
        Some(R {
            flags: F(7),
            offset: 1,
            size: 4,
        })
    } else {
        None
    };
    println!("{:?}", r.as_slice());
    println!("{:?}", list(Some(5u32)));
    println!(
        "{:?} {:?} {:?}",
        list(Some(5u64)),
        list(Some(5u8)),
        list(Some(&3))
    );
    println!("{:?} {:?}", list::<R>(None), list(Some((1u8, 2u32))));
    println!("{:?}", list(Some(true)));
    println!("{}", offset_of!(N, a) != offset_of!(N, b));
    println!(
        "{}",
        offset_of!(N, c.e) - offset_of!(N, c) == offset_of!(In, e)
    );
    println!(
        "{}",
        offset_of!(N, c.e.2) - offset_of!(N, c.e) == offset_of!((u8, u32, [u16; 3]), 2)
    );
    println!("{}", offset_of!(In, d) != offset_of!(In, e.1));
    let n = N {
        a: 1,
        b: None,
        c: In {
            d: 2,
            e: (3, 4, [5; 3]),
        },
    };
    println!(
        "{}",
        unsafe { *(&raw const n).byte_add(offset_of!(N, c.e.1)).cast::<u32>() }
            + n.a as u32
            + n.c.d as u32
            + n.b.is_none() as u32
            + n.c.e.0 as u32
    );
    let e = [E::A(1), E::B { x: 2, y: 3 }, E::C(4)];
    println!(
        "{}",
        e.iter()
            .map(|e| match e {
                E::A(a) => *a as u64,
                E::B { x, y } => *x as u64 + *y as u64,
                E::C(c) => *c,
            })
            .sum::<u64>()
    );
}
