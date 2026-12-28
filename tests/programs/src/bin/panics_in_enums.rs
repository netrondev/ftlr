//! A field of an enum panics while it is destroyed: the others are still destroyed.
struct D(u32);
impl Drop for D {
    fn drop(&mut self) {
        println!("drop {}", self.0);
        if self.0 % 10 == 1 && !std::thread::panicking() {
            panic!()
        }
    }
}
enum E {
    A(D),
    B(D, D, D),
    C { y: Option<D>, x: D },
    N,
}
enum G<T> {
    A(T, T),
    B(T),
}
fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    let t = |n: u32, f: fn()| println!("{n}: {}", std::panic::catch_unwind(f).is_err());
    t(1, || {
        let _x = E::B(D(1), D(2), D(3));
    });
    t(2, || {
        let _x = E::B(D(4), D(11), D(5));
    });
    t(3, || {
        let _x = E::C {
            y: Some(D(21)),
            x: D(6),
        };
    });
    t(4, || {
        let _x = E::C {
            x: D(31),
            y: Some(D(7)),
        };
    });
    t(5, || drop(E::A(D(41))));
    t(6, || {
        matches!(E::B(D(51), D(8), D(9)), E::A(ref x) if x.0 == 1);
    });
    t(7, || {
        let _x = G::A(D(61), D(10));
    });
    t(8, || {
        let _x = vec![G::A(D(71), D(12)), G::B(D(13))];
    });
    t(9, || {
        let x = E::B(D(81), D(14), D(91));
        if let E::B(a, ..) = x {
            drop(a)
        }
    });
    t(10, || drop(E::N));
}
