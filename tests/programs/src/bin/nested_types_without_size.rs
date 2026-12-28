//! Structs in structs whose last field becomes a slice or a `dyn Trait`.
use std::mem::ManuallyDrop as M;
#[repr(C)]
struct A<T: ?Sized> {
    p: u8,
    tail: T,
}
#[repr(C)]
struct B<T: ?Sized> {
    p: u16,
    tail: M<T>,
}
#[repr(C)]
struct C<X, T: ?Sized> {
    x: X,
    tail: B<T>,
}
fn main() {
    let a = A {
        p: 1,
        tail: A {
            p: 2,
            tail: [3u16, 4, 5],
        },
    };
    let d: &A<A<[u16]>> = &a;
    println!(
        "{} {} {:?} {}",
        d.p,
        d.tail.p,
        &d.tail.tail,
        std::mem::size_of_val(d)
    );
    let b = B {
        p: 1,
        tail: M::new([1u8, 2]),
    };
    let d: &B<[u8]> = &b;
    println!("{} {:?} {}", d.p, &*d.tail, std::mem::size_of_val(d));
    let mut c = B {
        p: 1,
        tail: M::new(A {
            p: 0,
            tail: [2u8, 3, 4, 5],
        }),
    };
    let d: &mut B<A<[u8]>> = &mut c;
    d.tail.tail[2] = 9;
    println!("{} {:?} {}", d.p, &d.tail.tail, std::mem::size_of_val(d));
    let e = A {
        p: 0,
        tail: B {
            p: 1,
            tail: M::new(B {
                p: 2,
                tail: M::new([3u16, 4, 5]),
            }),
        },
    };
    let d: &A<B<B<[u16]>>> = &e;
    println!("{:?} {}", &*d.tail.tail.tail, std::mem::size_of_val(d));
    let f = C {
        x: "x",
        tail: B {
            p: 3,
            tail: M::new(A { p: 0, tail: 5u32 }),
        },
    };
    let d: &C<&str, A<dyn std::fmt::Debug>> = &f;
    println!("{} {} {:?}", d.x, d.tail.p, &d.tail.tail.tail);
    let g: Box<A<A<dyn Fn(u8) -> u8>>> = Box::new(A {
        p: 1,
        tail: A {
            p: 2,
            tail: |x| x + 1,
        },
    });
    println!("{}", (g.tail.tail)(3));
}
